export const GITHUB_RELEASES_API = 'https://api.github.com/repos/wmsir/ClearDiff/releases/latest';
export const GITHUB_RELEASES_PAGE = 'https://github.com/wmsir/ClearDiff/releases';

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  releaseName: string;
  releaseNotes: string;
  publishedAt: string;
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

function sanitizeReleaseUrl(raw: unknown): string {
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    if (trimmed.startsWith('https://github.com/wmsir/ClearDiff/')) {
      return trimmed;
    }
  }
  return GITHUB_RELEASES_PAGE;
}

export async function checkForUpdates(
  currentVersion: string,
  timeoutMs = 9000,
): Promise<UpdateCheckResult> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), timeoutMs);
  try {
    const resp = await fetch(GITHUB_RELEASES_API, {
      method: 'GET',
      headers: {
        Accept: 'application/vnd.github+json',
      },
      cache: 'no-store',
      signal: controller.signal,
    });
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}`);
    }
    const data = (await resp.json()) as {
      tag_name?: string;
      name?: string;
      html_url?: string;
      body?: string;
      published_at?: string;
    };
    const latestVersion = normalizeVersion(data.tag_name || data.name || '');
    if (!latestVersion) {
      throw new Error('Invalid release payload');
    }
    const currentNorm = normalizeVersion(currentVersion);
    return {
      currentVersion: currentNorm,
      latestVersion,
      hasUpdate: compareSemver(latestVersion, currentNorm) > 0,
      releaseUrl: sanitizeReleaseUrl(data.html_url),
      releaseName: (data.name || `v${latestVersion}`).trim(),
      releaseNotes: (data.body || '').trim(),
      publishedAt: (data.published_at || '').trim(),
    };
  } finally {
    window.clearTimeout(timer);
  }
}
