/**
 * HarmonyOS Native HTTP Remote Engine (WebDAV + Cloud Drives).
 *
 * Uses `HarmonyBridge.harmonyHttpRequest` so HarmonyOS PC can browse, compare, read,
 * and write WebDAV servers (`PROPFIND`, `GET`, `PUT`, `DELETE`, `MKCOL`, `MOVE`) and
 * Cloud Drive REST APIs (OneDrive, Dropbox, Google Drive, Aliyun Drive, Baidu Netdisk)
 * directly without requiring the desktop native runtime.
 */

import type {
  RemoteEntry,
  RemoteProfile,
  RemoteProtocol,
  RemoteSecret,
  RemoteTestResult,
} from '../types';
import {
  base64ToBytes,
  bytesToBase64,
  encUtf8,
  getHarmonyBridge,
  type HarmonyHttpRequestDto,
  type HarmonyHttpResponseDto,
} from './bridgeDemo';

const MAX_REMOTE_ENTRIES = 25_000;
const DEFAULT_MAX_REMOTE_DEPTH = 16;
const MAX_CLOUD_PAGES = 100;
const DEFAULT_HTTP_TIMEOUT_MS = 20_000;
const GDRIVE_FOLDER_MIME = 'application/vnd.google-apps.folder';

// ---------- Public Availability Check ----------

/**
 * Returns `true` when the active HarmonyOS bridge exposes `harmonyHttpRequest`.
 */
export function isHarmonyHttpAvailable(): boolean {
  const bridge = getHarmonyBridge();
  return Boolean(bridge && typeof bridge.harmonyHttpRequest === 'function');
}

// ---------- Low-Level HTTP & Path Security Helpers ----------

function rejectControlChars(val: string, label: string): void {
  if (/[\r\n\0]/.test(val)) {
    throw new Error(`${label} 包含非法控制字符 / ${label} contains disallowed control characters`);
  }
}

function normalizeRemoteRelPath(raw: string): string {
  const trimmed = (raw || '').trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
  if (!trimmed) return '';
  const segs = trimmed.split('/').filter((s) => s.length > 0 && s !== '.');
  for (const seg of segs) {
    if (seg === '..' || /[\u0000-\u001f\u007f]/.test(seg)) {
      throw new Error(`非法远程相对路径 / Invalid remote path segment: ${raw}`);
    }
  }
  return segs.join('/');
}

function joinRemotePaths(a: string, b: string): string {
  const left = normalizeRemoteRelPath(a);
  const right = normalizeRemoteRelPath(b);
  if (!left) return right;
  if (!right) return left;
  return `${left}/${right}`;
}

function isSafeChildName(name: string): boolean {
  const t = name.trim();
  return (
    t.length > 0 &&
    t !== '.' &&
    t !== '..' &&
    !t.includes('/') &&
    !t.includes('\\') &&
    !/[\u0000-\u001f\u007f]/.test(t)
  );
}

function percentEncodeSegment(seg: string): string {
  return encodeURIComponent(seg).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
}

function encodeUrlPathSegments(rel: string): string {
  const norm = normalizeRemoteRelPath(rel);
  if (!norm) return '';
  return norm.split('/').map(percentEncodeSegment).join('/');
}

function percentDecodeSafe(raw: string): string {
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function stripUrlOrigin(raw: string): string {
  const trimmed = raw.trim();
  const match = /^https?:\/\/[^/]+(.*)$/i.exec(trimmed);
  if (match) {
    const rest = match[1] || '/';
    return rest.split('?')[0] || '/';
  }
  return trimmed.split('?')[0] || '/';
}

function isLoopbackUrl(url: string): boolean {
  const m = /^https?:\/\/([^/:?#]+)/i.exec(url.trim());
  if (!m) return false;
  const host = m[1].toLowerCase();
  return host === 'localhost' || host === '127.0.0.1' || host === '[::1]';
}

function validateHttpUrl(url: string, requireHttpsUnlessLoopback = false): void {
  const trimmed = url.trim();
  if (!trimmed || /[\u0000-\u001f\u007f\s]/.test(trimmed)) {
    throw new Error('远程 URL 格式无效 / Invalid remote URL');
  }
  if (!/^https?:\/\/[^/\s?#]+/i.test(trimmed)) {
    throw new Error(`仅允许 http:// 或 https:// 地址 / Only http:// or https:// URLs are allowed: ${trimmed}`);
  }
  if (requireHttpsUnlessLoopback && trimmed.toLowerCase().startsWith('http://') && !isLoopbackUrl(trimmed)) {
    throw new Error(`云盘接口仅允许安全的 HTTPS 地址 / Cloud APIs require HTTPS: ${trimmed}`);
  }
}

async function callHarmonyHttp(req: HarmonyHttpRequestDto): Promise<HarmonyHttpResponseDto> {
  const bridge = getHarmonyBridge();
  if (!bridge || typeof bridge.harmonyHttpRequest !== 'function') {
    throw new Error(
      '当前环境未启用鸿蒙原生网络桥接 / HarmonyOS native HTTP bridge is unavailable',
    );
  }
  validateHttpUrl(req.url, false);
  const payload: HarmonyHttpRequestDto = {
    url: req.url,
    method: (req.method || 'GET').toUpperCase(),
    headers: req.headers ?? {},
    ...(req.bodyBase64 !== undefined ? { bodyBase64: req.bodyBase64 } : {}),
    ...(req.bodyText !== undefined ? { bodyText: req.bodyText } : {}),
    timeoutMs: Math.max(1000, Math.min(30_000, req.timeoutMs ?? DEFAULT_HTTP_TIMEOUT_MS)),
  };
  const raw = await bridge.harmonyHttpRequest(JSON.stringify(payload));
  let parsed: Partial<HarmonyHttpResponseDto>;
  try {
    parsed = JSON.parse(raw || '{}') as Partial<HarmonyHttpResponseDto>;
  } catch {
    throw new Error('网络桥接返回了无效的响应数据 / Native HTTP bridge returned invalid JSON');
  }
  const normalizedHeaders: Record<string, string> = {};
  if (parsed.headers && typeof parsed.headers === 'object') {
    for (const [k, v] of Object.entries(parsed.headers)) {
      normalizedHeaders[k.toLowerCase()] = String(v);
    }
  }
  return {
    ok: Boolean(parsed.ok),
    status: Number(parsed.status) || 0,
    headers: normalizedHeaders,
    bodyBase64: typeof parsed.bodyBase64 === 'string' ? parsed.bodyBase64 : '',
    bodyText: typeof parsed.bodyText === 'string' ? parsed.bodyText : '',
    ...(typeof parsed.error === 'string' ? { error: parsed.error } : {}),
  };
}

function responseToBytes(resp: HarmonyHttpResponseDto): Uint8Array {
  if (resp.bodyBase64) return base64ToBytes(resp.bodyBase64);
  if (resp.bodyText) return encUtf8(resp.bodyText);
  return new Uint8Array(0);
}

function responseToJson(resp: HarmonyHttpResponseDto, label: string): Record<string, unknown> {
  const txt = resp.bodyText || (resp.bodyBase64 ? new TextDecoder('utf-8').decode(base64ToBytes(resp.bodyBase64)) : '');
  if (!txt.trim()) return {};
  try {
    const parsed = JSON.parse(txt) as unknown;
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, unknown>) : {};
  } catch (err) {
    throw new Error(`解析 ${label} JSON 响应失败 / Failed to parse ${label} JSON: ${err instanceof Error ? err.message : String(err)}`);
  }
}

function parseTimestampMs(raw: unknown): number {
  if (typeof raw === 'number' && Number.isFinite(raw)) {
    return raw > 1e12 ? Math.floor(raw) : Math.floor(raw * 1000);
  }
  if (typeof raw !== 'string' || !raw.trim()) return 0;
  const ms = Date.parse(raw.trim());
  return Number.isFinite(ms) ? ms : 0;
}

function effectiveBearerToken(secret: RemoteSecret, providerLabel: string): string {
  const tok = (secret.accessToken?.trim() || secret.password?.trim() || '');
  if (!tok) {
    throw new Error(`${providerLabel} 访问令牌不能为空 / ${providerLabel} access token is required`);
  }
  rejectControlChars(tok, `${providerLabel} accessToken`);
  return tok;
}

function resolveApiBase(profile: RemoteProfile, defaultBase: string): { apiBase: string; allowLoopback: boolean } {
  const custom = (profile.apiEndpoint?.trim() || profile.host?.trim() || '');
  let apiBase: string;
  if (!custom) {
    apiBase = defaultBase;
  } else if (/^https?:\/\//i.test(custom)) {
    apiBase = custom.replace(/\/+$/, '');
  } else {
    const scheme = profile.useTls ? 'https' : 'http';
    apiBase = `${scheme}://${custom.replace(/\/+$/, '')}`;
  }
  const allowLoopback = isLoopbackUrl(apiBase);
  validateHttpUrl(apiBase, !allowLoopback);
  return { apiBase, allowLoopback };
}

function encodeDropboxApiArg(obj: Record<string, unknown>): string {
  const raw = JSON.stringify(obj);
  let out = '';
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if (code >= 0x20 && code <= 0x7e) {
      out += raw[i];
    } else {
      out += `\\u${code.toString(16).padStart(4, '0')}`;
    }
  }
  return out;
}

function decodeXmlEntities(s: string): string {
  return s
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex: string) => String.fromCodePoint(parseInt(hex, 16)))
    .replace(/&#(\d+);/g, (_, dec: string) => String.fromCodePoint(parseInt(dec, 10)))
    .replace(/&amp;/g, '&');
}

// ---------- WebDAV Multistatus XML Parser & Operations ----------

export interface WebDavChildItem {
  name: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
}

/**
 * Parses a WebDAV `PROPFIND` 207 Multi-Status XML response into direct child entries,
 * skipping the requested collection itself and rejecting unsafe names (`..`, control chars).
 */
export function parseWebDavMultistatusXml(xml: string, requestUrl: string): WebDavChildItem[] {
  const reqPath = percentDecodeSafe(stripUrlOrigin(requestUrl)).replace(/\/+$/, '');
  const items: WebDavChildItem[] = [];
  const respRegex = /<(?:[A-Za-z0-9_-]+:)?response\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z0-9_-]+:)?response>/gi;
  let m: RegExpExecArray | null;

  while ((m = respRegex.exec(xml)) !== null) {
    const block = m[1];
    const hrefMatch = /<(?:[A-Za-z0-9_-]+:)?href\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z0-9_-]+:)?href>/i.exec(block);
    if (!hrefMatch) continue;
    const rawHref = decodeXmlEntities(hrefMatch[1].trim());
    const decPath = percentDecodeSafe(stripUrlOrigin(rawHref));
    const trimmed = decPath.replace(/\/+$/, '');
    if (!trimmed || trimmed === reqPath) continue;

    const baseName = (trimmed.split('/').pop() || '').trim();
    if (!isSafeChildName(baseName)) continue;

    const hasCollection = /<(?:[A-Za-z0-9_-]+:)?collection\b[^>]*\/?>/i.test(block);
    const isDir = hasCollection || decPath.endsWith('/');

    const lenMatch = /<(?:[A-Za-z0-9_-]+:)?getcontentlength\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z0-9_-]+:)?getcontentlength>/i.exec(block);
    const parsedSize = lenMatch ? Number(lenMatch[1].trim()) : 0;
    const size = isDir || !Number.isFinite(parsedSize) || parsedSize < 0 ? 0 : Math.floor(parsedSize);

    const modMatch = /<(?:[A-Za-z0-9_-]+:)?getlastmodified\b[^>]*>([\s\S]*?)<\/(?:[A-Za-z0-9_-]+:)?getlastmodified>/i.exec(block);
    const modifiedMs = modMatch ? parseTimestampMs(decodeXmlEntities(modMatch[1].trim())) : 0;

    items.push({ name: baseName, isDir, size, modifiedMs });
  }
  return items;
}

class HarmonyWebDavClient {
  private readonly baseUrl: string;
  private readonly basePath: string;
  private readonly authHeader: string | null;

  constructor(profile: RemoteProfile, secret: RemoteSecret) {
    const rawHost = (profile.apiEndpoint?.trim() || profile.host?.trim() || '');
    if (!rawHost) {
      throw new Error('WebDAV 服务器地址不能为空 / WebDAV host/URL is required');
    }
    rejectControlChars(rawHost, 'WebDAV host');
    rejectControlChars(profile.username || '', 'WebDAV username');
    rejectControlChars(secret.password || '', 'WebDAV password');

    if (/^https?:\/\//i.test(rawHost)) {
      this.baseUrl = rawHost.replace(/\/+$/, '');
    } else {
      const scheme = profile.useTls ? 'https' : 'http';
      const defaultPort = profile.useTls ? 443 : 80;
      const portPart = profile.port > 0 && profile.port !== defaultPort ? `:${profile.port}` : '';
      this.baseUrl = `${scheme}://${rawHost.replace(/\/+$/, '')}${portPart}`;
    }
    validateHttpUrl(this.baseUrl, false);
    this.basePath = normalizeRemoteRelPath(profile.basePath || '');

    if (profile.username || secret.password) {
      const creds = `${profile.username || ''}:${secret.password || ''}`;
      this.authHeader = `Basic ${bytesToBase64(encUtf8(creds))}`;
    } else {
      this.authHeader = null;
    }
  }

  private headers(extra?: Record<string, string>): Record<string, string> {
    const h: Record<string, string> = { ...(extra ?? {}) };
    if (this.authHeader) {
      h.Authorization = this.authHeader;
    }
    return h;
  }

  private buildUrl(relPath: string, trailingSlash: boolean): string {
    const joined = joinRemotePaths(this.basePath, relPath);
    let out = this.baseUrl;
    if (joined) {
      out += `/${encodeUrlPathSegments(joined)}`;
    }
    if (trailingSlash && !out.endsWith('/')) {
      out += '/';
    }
    return out;
  }

  async propfindDepthOne(relDir: string): Promise<WebDavChildItem[]> {
    const url = this.buildUrl(relDir, true);
    const bodyText =
      '<?xml version="1.0" encoding="utf-8"?>' +
      '<d:propfind xmlns:d="DAV:"><d:prop>' +
      '<d:resourcetype/><d:getcontentlength/><d:getlastmodified/>' +
      '</d:prop></d:propfind>';
    const resp = await callHarmonyHttp({
      url,
      method: 'PROPFIND',
      headers: this.headers({
        Depth: '1',
        'Content-Type': 'application/xml; charset=utf-8',
      }),
      bodyText,
    });
    if (resp.status !== 207 && resp.status !== 200) {
      throw new Error(resp.error || `WebDAV PROPFIND 失败 (HTTP ${resp.status})`);
    }
    const xml = resp.bodyText || new TextDecoder('utf-8').decode(responseToBytes(resp));
    return parseWebDavMultistatusXml(xml, url);
  }

  async testConnection(subPath: string, protocol: RemoteProtocol = 'webdav'): Promise<RemoteTestResult> {
    const entries = await this.propfindDepthOne(subPath);
    return {
      ok: true,
      protocol,
      summary: `WebDAV 连接成功（当前目录 ${entries.length} 项） / WebDAV connected (${entries.length} entries)`,
      sampleEntries: entries.length,
    };
  }

  async listRecursive(subPath: string, maxDepth?: number | null): Promise<RemoteEntry[]> {
    const rootRel = normalizeRemoteRelPath(subPath);
    const effDepth =
      typeof maxDepth === 'number' && Number.isFinite(maxDepth)
        ? Math.max(0, Math.min(DEFAULT_MAX_REMOTE_DEPTH, Math.floor(maxDepth)))
        : DEFAULT_MAX_REMOTE_DEPTH;

    const results: RemoteEntry[] = [];
    const queue: Array<{ relDir: string; depth: number }> = [{ relDir: '', depth: 0 }];
    const visited = new Set<string>(['']);

    while (queue.length > 0 && results.length < MAX_REMOTE_ENTRIES) {
      const cur = queue.shift()!;
      if (cur.depth > effDepth) continue;
      const queryPath = joinRemotePaths(rootRel, cur.relDir);
      const children = await this.propfindDepthOne(queryPath);
      for (const ch of children) {
        if (results.length >= MAX_REMOTE_ENTRIES) break;
        const childRel = cur.relDir ? `${cur.relDir}/${ch.name}` : ch.name;
        results.push({
          relPath: childRel,
          isDir: ch.isDir,
          size: ch.size,
          modifiedMs: ch.modifiedMs,
        });
        if (ch.isDir && cur.depth < effDepth && !visited.has(childRel)) {
          visited.add(childRel);
          queue.push({ relDir: childRel, depth: cur.depth + 1 });
        }
      }
    }
    return results;
  }

  async readBytes(relPath: string): Promise<Uint8Array> {
    const url = this.buildUrl(relPath, false);
    const resp = await callHarmonyHttp({
      url,
      method: 'GET',
      headers: this.headers(),
    });
    if (!resp.ok) {
      throw new Error(resp.error || `WebDAV 下载失败 (HTTP ${resp.status})`);
    }
    return responseToBytes(resp);
  }

  async createDir(relPath: string): Promise<void> {
    const clean = normalizeRemoteRelPath(relPath);
    if (!clean) return;
    const url = this.buildUrl(clean, true);
    const resp = await callHarmonyHttp({
      url,
      method: 'MKCOL',
      headers: this.headers(),
    });
    if (resp.ok || resp.status === 405 || resp.status === 409) {
      return;
    }
    throw new Error(resp.error || `WebDAV 创建目录失败 (HTTP ${resp.status})`);
  }

  async writeBytes(relPath: string, bytes: Uint8Array): Promise<void> {
    const clean = normalizeRemoteRelPath(relPath);
    if (!clean) {
      throw new Error('WebDAV 写入路径不能为空 / WebDAV write path cannot be empty');
    }
    const lastSlash = clean.lastIndexOf('/');
    if (lastSlash > 0) {
      let acc = '';
      for (const seg of clean.slice(0, lastSlash).split('/')) {
        acc = acc ? `${acc}/${seg}` : seg;
        try {
          await this.createDir(acc);
        } catch {
          // ignore if parent already exists or server forbids intermediate MKCOL
        }
      }
    }
    const url = this.buildUrl(clean, false);
    const resp = await callHarmonyHttp({
      url,
      method: 'PUT',
      headers: this.headers({ 'Content-Type': 'application/octet-stream' }),
      bodyBase64: bytesToBase64(bytes),
    });
    if (!resp.ok) {
      throw new Error(resp.error || `WebDAV 上传失败 (HTTP ${resp.status})`);
    }
  }

  async deletePath(relPath: string, isDir = false): Promise<void> {
    const clean = normalizeRemoteRelPath(relPath);
    if (!clean) {
      throw new Error('WebDAV 删除路径不能为空 / WebDAV delete path cannot be empty');
    }
    const url = this.buildUrl(clean, isDir);
    const resp = await callHarmonyHttp({
      url,
      method: 'DELETE',
      headers: this.headers(),
    });
    if (!resp.ok && resp.status !== 204) {
      throw new Error(resp.error || `WebDAV 删除失败 (HTTP ${resp.status})`);
    }
  }

  async movePath(oldPath: string, newPath: string): Promise<void> {
    const oldClean = normalizeRemoteRelPath(oldPath);
    const newClean = normalizeRemoteRelPath(newPath);
    if (!oldClean || !newClean) {
      throw new Error('WebDAV 移动路径不能为空 / WebDAV move paths cannot be empty');
    }
    if (oldClean === newClean) return;
    const srcUrl = this.buildUrl(oldClean, false);
    const dstUrl = this.buildUrl(newClean, false);
    const resp = await callHarmonyHttp({
      url: srcUrl,
      method: 'MOVE',
      headers: this.headers({
        Destination: dstUrl,
        Overwrite: 'T',
      }),
    });
    if (!resp.ok && resp.status !== 201 && resp.status !== 204) {
      throw new Error(resp.error || `WebDAV MOVE 失败 (HTTP ${resp.status})`);
    }
  }
}

// ---------- Cloud Drive REST Adapters (OneDrive, Dropbox, Google Drive, Aliyun, Baidu) ----------

async function downloadWithOptionalRedirect(
  url: string,
  headers: Record<string, string>,
  allowLoopback: boolean,
  label: string,
): Promise<Uint8Array> {
  validateHttpUrl(url, !allowLoopback);
  const first = await callHarmonyHttp({ url, method: 'GET', headers });
  if (first.status >= 300 && first.status < 400 && first.headers.location) {
    const loc = first.headers.location.trim();
    validateHttpUrl(loc, !allowLoopback);
    // Never forward Bearer Authorization headers across redirects to pre-signed CDN URLs
    const second = await callHarmonyHttp({ url: loc, method: 'GET', headers: {} });
    if (!second.ok) {
      throw new Error(second.error || `${label} 重定向下载失败 (HTTP ${second.status})`);
    }
    return responseToBytes(second);
  }
  if (!first.ok) {
    throw new Error(first.error || `${label} 下载失败 (HTTP ${first.status})`);
  }
  return responseToBytes(first);
}

function shouldUseCloudWebDavBridge(
  profile: RemoteProfile,
  secret: RemoteSecret,
  officialHosts: string[],
): boolean {
  const endpoint = (profile.apiEndpoint?.trim() || profile.host?.trim() || '').toLowerCase();
  if (!endpoint) return false;
  if (endpoint.includes('/dav') || endpoint.includes('webdav')) return true;
  return (
    !secret.accessToken?.trim() &&
    Boolean(profile.username?.trim() || secret.password) &&
    !officialHosts.some((h) => endpoint.includes(h))
  );
}

// 1. OneDrive (Microsoft Graph v1.0)
async function oneDriveListOnce(
  apiBase: string,
  drivePrefix: string,
  fullRel: string,
  token: string,
  allowLoopback: boolean,
  top?: number,
): Promise<WebDavChildItem[]> {
  const enc = encodeUrlPathSegments(fullRel);
  const base = enc
    ? `${apiBase}${drivePrefix}:/${enc}:/children`
    : `${apiBase}${drivePrefix}/children`;
  let nextUrl: string | null = top ? `${base}?$top=${top}` : base;
  const seen = new Set<string>();
  const out: WebDavChildItem[] = [];
  let pages = 0;

  while (nextUrl && pages < MAX_CLOUD_PAGES && !seen.has(nextUrl)) {
    seen.add(nextUrl);
    validateHttpUrl(nextUrl, !allowLoopback);
    pages++;
    const resp = await callHarmonyHttp({
      url: nextUrl,
      method: 'GET',
      headers: { Authorization: `Bearer ${token}` },
    });
    if (!resp.ok) {
      throw new Error(resp.error || `OneDrive 列表请求失败 (HTTP ${resp.status})`);
    }
    const json = responseToJson(resp, 'OneDrive');
    const items = Array.isArray(json.value) ? json.value : [];
    for (const rawItem of items) {
      if (!rawItem || typeof rawItem !== 'object') continue;
      const item = rawItem as Record<string, unknown>;
      const name = typeof item.name === 'string' ? item.name : '';
      if (!isSafeChildName(name)) continue;
      const isDir = item.folder !== undefined && item.folder !== null;
      const size = isDir ? 0 : Number(item.size) || 0;
      const modifiedMs = parseTimestampMs(item.lastModifiedDateTime);
      out.push({ name, isDir, size, modifiedMs });
      if (out.length >= MAX_REMOTE_ENTRIES) return out;
    }
    if (top) break;
    nextUrl = typeof json['@odata.nextLink'] === 'string' ? json['@odata.nextLink'] : null;
  }
  return out;
}

// 2. Dropbox (API v2)
function dropboxEndpoints(profile: RemoteProfile): {
  rpcBase: string;
  contentBase: string;
  allowLoopback: boolean;
} {
  const hasCustom = Boolean(profile.apiEndpoint?.trim() || profile.host?.trim());
  if (hasCustom) {
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://api.dropboxapi.com/2');
    const v2 = apiBase.endsWith('/2') ? apiBase : `${apiBase}/2`;
    return { rpcBase: v2, contentBase: v2, allowLoopback };
  }
  return {
    rpcBase: 'https://api.dropboxapi.com/2',
    contentBase: 'https://content.dropboxapi.com/2',
    allowLoopback: false,
  };
}

function dropboxPath(basePath: string, rel: string): string {
  const joined = joinRemotePaths(basePath, rel);
  return joined ? `/${joined}` : '';
}

// 3. Google Drive (API v3)
function escapeGDriveQuery(s: string): string {
  return s.replace(/\\/g, '\\\\').replace(/'/g, "\\'");
}

async function gdriveQueryFiles(
  apiBase: string,
  token: string,
  allowLoopback: boolean,
  q: string,
  pageSize: number,
  pageToken?: string,
): Promise<{
  items: Array<{ id: string; name: string; isDir: boolean; size: number; modifiedMs: number }>;
  nextPageToken: string | null;
}> {
  const params = new URLSearchParams({
    q,
    fields: 'nextPageToken,files(id,name,mimeType,size,modifiedTime)',
    pageSize: String(pageSize),
    supportsAllDrives: 'true',
    includeItemsFromAllDrives: 'true',
  });
  if (pageToken) params.set('pageToken', pageToken);
  const url = `${apiBase}/drive/v3/files?${params.toString()}`;
  validateHttpUrl(url, !allowLoopback);
  const resp = await callHarmonyHttp({
    url,
    method: 'GET',
    headers: { Authorization: `Bearer ${token}` },
  });
  if (!resp.ok) {
    throw new Error(resp.error || `Google Drive 查询失败 (HTTP ${resp.status})`);
  }
  const json = responseToJson(resp, 'Google Drive');
  const files = Array.isArray(json.files) ? json.files : [];
  const items: Array<{ id: string; name: string; isDir: boolean; size: number; modifiedMs: number }> = [];
  for (const raw of files) {
    if (!raw || typeof raw !== 'object') continue;
    const f = raw as Record<string, unknown>;
    const id = typeof f.id === 'string' ? f.id : '';
    const name = typeof f.name === 'string' ? f.name : '';
    if (!id || !isSafeChildName(name)) continue;
    const isDir = f.mimeType === GDRIVE_FOLDER_MIME;
    const size = isDir ? 0 : Number(f.size) || 0;
    const modifiedMs = parseTimestampMs(f.modifiedTime);
    items.push({ id, name, isDir, size, modifiedMs });
  }
  const nextPageToken =
    typeof json.nextPageToken === 'string' && json.nextPageToken ? json.nextPageToken : null;
  return { items, nextPageToken };
}

async function gdriveResolvePath(
  apiBase: string,
  rootId: string,
  fullRel: string,
  token: string,
  allowLoopback: boolean,
): Promise<{ id: string; isDir: boolean } | null> {
  const clean = normalizeRemoteRelPath(fullRel);
  if (!clean) return { id: rootId, isDir: true };
  let curId = rootId;
  let curIsDir = true;
  for (const seg of clean.split('/')) {
    const q = `'${escapeGDriveQuery(curId)}' in parents and name = '${escapeGDriveQuery(seg)}' and trashed = false`;
    const { items } = await gdriveQueryFiles(apiBase, token, allowLoopback, q, 10);
    if (items.length === 0) return null;
    curId = items[0].id;
    curIsDir = items[0].isDir;
  }
  return { id: curId, isDir: curIsDir };
}

// 4. Aliyun Drive (OpenAPI Bearer)
async function aliyunPost(
  apiBase: string,
  path: string,
  body: Record<string, unknown>,
  token: string,
  allowLoopback: boolean,
  label: string,
): Promise<Record<string, unknown>> {
  const url = `${apiBase}${path}`;
  validateHttpUrl(url, !allowLoopback);
  const resp = await callHarmonyHttp({
    url,
    method: 'POST',
    headers: {
      Authorization: `Bearer ${token}`,
      'Content-Type': 'application/json',
    },
    bodyText: JSON.stringify(body),
  });
  if (!resp.ok) {
    throw new Error(resp.error || `阿里云盘 ${label} 失败 (HTTP ${resp.status})`);
  }
  return responseToJson(resp, `Aliyun Drive ${label}`);
}

async function aliyunResolveDriveId(
  apiBase: string,
  profile: RemoteProfile,
  token: string,
  allowLoopback: boolean,
): Promise<string> {
  if (profile.driveId?.trim()) return profile.driveId.trim();
  const val = await aliyunPost(apiBase, '/adrive/v1.0/user/getDriveInfo', {}, token, allowLoopback, 'getDriveInfo');
  const did =
    (typeof val.default_drive_id === 'string' && val.default_drive_id) ||
    (typeof val.resource_drive_id === 'string' && val.resource_drive_id) ||
    (typeof val.backup_drive_id === 'string' && val.backup_drive_id) ||
    '';
  if (!did) {
    throw new Error('阿里云盘未返回 default_drive_id / Aliyun Drive did not return default_drive_id');
  }
  return did;
}

async function aliyunListById(
  apiBase: string,
  driveId: string,
  parentId: string,
  token: string,
  allowLoopback: boolean,
  limit = 100,
  singlePage = false,
): Promise<Array<{ id: string; name: string; isDir: boolean; size: number; modifiedMs: number }>> {
  let marker = '';
  const seen = new Set<string>();
  const out: Array<{ id: string; name: string; isDir: boolean; size: number; modifiedMs: number }> = [];
  let pages = 0;

  while (pages < MAX_CLOUD_PAGES) {
    pages++;
    const body: Record<string, unknown> = {
      drive_id: driveId,
      parent_file_id: parentId,
      limit,
    };
    if (marker) body.marker = marker;
    const val = await aliyunPost(apiBase, '/adrive/v1.0/openFile/list', body, token, allowLoopback, 'openFile/list');
    const items = Array.isArray(val.items) ? val.items : [];
    for (const raw of items) {
      if (!raw || typeof raw !== 'object') continue;
      const it = raw as Record<string, unknown>;
      const id = typeof it.file_id === 'string' ? it.file_id : '';
      const name = typeof it.name === 'string' ? it.name : '';
      if (!id || !isSafeChildName(name)) continue;
      const isDir = it.type === 'folder';
      const size = isDir ? 0 : Number(it.size) || 0;
      const modifiedMs = parseTimestampMs(it.updated_at);
      out.push({ id, name, isDir, size, modifiedMs });
      if (out.length >= MAX_REMOTE_ENTRIES) return out;
    }
    if (singlePage) break;
    const next = typeof val.next_marker === 'string' ? val.next_marker : '';
    if (!next || seen.has(next)) break;
    seen.add(next);
    marker = next;
  }
  return out;
}

async function aliyunResolvePath(
  apiBase: string,
  driveId: string,
  fullRel: string,
  token: string,
  allowLoopback: boolean,
): Promise<{ id: string; isDir: boolean } | null> {
  const clean = normalizeRemoteRelPath(fullRel);
  if (!clean) return { id: 'root', isDir: true };
  let curId = 'root';
  let curIsDir = true;
  for (const seg of clean.split('/')) {
    const children = await aliyunListById(apiBase, driveId, curId, token, allowLoopback, 100, false);
    const match = children.find((c) => c.name === seg);
    if (!match) return null;
    curId = match.id;
    curIsDir = match.isDir;
  }
  return { id: curId, isDir: curIsDir };
}

// 5. Baidu Netdisk (OpenAPI xpan)
async function baiduListDirOnce(
  apiBase: string,
  dirAbs: string,
  token: string,
  allowLoopback: boolean,
  limit = 1000,
  singlePage = false,
): Promise<Array<{ fsId: number; name: string; isDir: boolean; size: number; modifiedMs: number }>> {
  let start = 0;
  const out: Array<{ fsId: number; name: string; isDir: boolean; size: number; modifiedMs: number }> = [];
  let pages = 0;

  while (pages < MAX_CLOUD_PAGES) {
    pages++;
    const params = new URLSearchParams({
      method: 'list',
      dir: dirAbs,
      start: String(start),
      limit: String(limit),
      access_token: token,
    });
    const url = `${apiBase}/rest/2.0/xpan/file?${params.toString()}`;
    validateHttpUrl(url, !allowLoopback);
    const resp = await callHarmonyHttp({ url, method: 'GET' });
    if (!resp.ok) {
      throw new Error(resp.error || `百度网盘列表请求失败 (HTTP ${resp.status})`);
    }
    const json = responseToJson(resp, 'Baidu Netdisk');
    const errno = Number(json.errno) || 0;
    if (errno !== 0) {
      throw new Error(`百度网盘接口返回错误 (errno=${errno}): ${String(json.errmsg || 'API error')}`);
    }
    const items = Array.isArray(json.list) ? json.list : [];
    for (const raw of items) {
      if (!raw || typeof raw !== 'object') continue;
      const it = raw as Record<string, unknown>;
      const fsId = Number(it.fs_id) || 0;
      const name = typeof it.server_filename === 'string' ? it.server_filename : '';
      if (!isSafeChildName(name)) continue;
      const isDir = Number(it.isdir) !== 0;
      const size = isDir ? 0 : Number(it.size) || 0;
      const modifiedMs = parseTimestampMs(it.server_mtime);
      out.push({ fsId, name, isDir, size, modifiedMs });
      if (out.length >= MAX_REMOTE_ENTRIES) return out;
    }
    if (singlePage || items.length < limit) break;
    start += items.length;
  }
  return out;
}

// ---------- Public Remote APIs ----------

/**
 * Tests connectivity to a WebDAV or Cloud Drive remote profile over `HarmonyBridge.harmonyHttpRequest`.
 */
export async function testHarmonyRemoteWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  subPath = '',
): Promise<RemoteTestResult> {
  const proto = profile.protocol;
  if (proto === 'webdav') {
    const dav = new HarmonyWebDavClient(profile, secret);
    return dav.testConnection(subPath, 'webdav');
  }
  if (proto === 'oneDrive') {
    const token = effectiveBearerToken(secret, 'OneDrive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://graph.microsoft.com/v1.0');
    const drivePrefix = profile.driveId?.trim()
      ? `/drives/${percentEncodeSegment(profile.driveId.trim())}/root`
      : '/me/drive/root';
    const full = joinRemotePaths(profile.basePath || '', subPath);
    const items = await oneDriveListOnce(apiBase, drivePrefix, full, token, allowLoopback, 20);
    return {
      ok: true,
      protocol: 'oneDrive',
      summary: `OneDrive 连接成功（当前目录 ${items.length} 项）`,
      sampleEntries: items.length,
    };
  }
  if (proto === 'dropbox') {
    const token = effectiveBearerToken(secret, 'Dropbox');
    const { rpcBase, allowLoopback } = dropboxEndpoints(profile);
    const url = `${rpcBase}/files/list_folder`;
    validateHttpUrl(url, !allowLoopback);
    const resp = await callHarmonyHttp({
      url,
      method: 'POST',
      headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      bodyText: JSON.stringify({
        path: dropboxPath(profile.basePath || '', subPath),
        recursive: false,
        include_deleted: false,
        limit: 20,
      }),
    });
    if (!resp.ok) throw new Error(resp.error || `Dropbox 测试连接失败 (HTTP ${resp.status})`);
    const json = responseToJson(resp, 'Dropbox');
    const count = Array.isArray(json.entries) ? json.entries.length : 0;
    return {
      ok: true,
      protocol: 'dropbox',
      summary: `Dropbox 连接成功（当前目录 ${count} 项）`,
      sampleEntries: count,
    };
  }
  if (proto === 'googleDrive') {
    const token = effectiveBearerToken(secret, 'Google Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://www.googleapis.com');
    const rootId = profile.driveId?.trim() || 'root';
    const full = joinRemotePaths(profile.basePath || '', subPath);
    const resolved = await gdriveResolvePath(apiBase, rootId, full, token, allowLoopback);
    if (!resolved) throw new Error(`Google Drive 目录不存在: ${full}`);
    const q = `'${escapeGDriveQuery(resolved.id)}' in parents and trashed = false`;
    const { items } = await gdriveQueryFiles(apiBase, token, allowLoopback, q, 20);
    return {
      ok: true,
      protocol: 'googleDrive',
      summary: `Google Drive 连接成功（当前目录 ${items.length} 项）`,
      sampleEntries: items.length,
    };
  }
  if (proto === 'aliyunDrive') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['openapi.alipan.com', 'openapi.aliyundrive.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.testConnection(subPath, 'aliyunDrive');
    }
    const token = effectiveBearerToken(secret, 'Aliyun Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://openapi.alipan.com');
    const driveId = await aliyunResolveDriveId(apiBase, profile, token, allowLoopback);
    const full = joinRemotePaths(profile.basePath || '', subPath);
    const resolved = await aliyunResolvePath(apiBase, driveId, full, token, allowLoopback);
    if (!resolved) throw new Error(`阿里云盘目录不存在: ${full}`);
    const items = await aliyunListById(apiBase, driveId, resolved.id, token, allowLoopback, 20, true);
    return {
      ok: true,
      protocol: 'aliyunDrive',
      summary: `阿里云盘连接成功（当前目录 ${items.length} 项）`,
      sampleEntries: items.length,
    };
  }
  if (proto === 'baiduNetdisk') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['pan.baidu.com', 'pcs.baidu.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.testConnection(subPath, 'baiduNetdisk');
    }
    const token = effectiveBearerToken(secret, 'Baidu Netdisk');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://pan.baidu.com');
    const joined = joinRemotePaths(profile.basePath || '', subPath);
    const dirAbs = joined ? `/${joined}` : '/';
    const items = await baiduListDirOnce(apiBase, dirAbs, token, allowLoopback, 20, true);
    return {
      ok: true,
      protocol: 'baiduNetdisk',
      summary: `百度网盘连接成功（当前目录 ${items.length} 项）`,
      sampleEntries: items.length,
    };
  }
  throw new Error(
    `当前鸿蒙 HTTP 远程引擎暂不支持协议 ${proto}（支持 WebDAV 及主流云盘）/ Protocol ${proto} is not supported by the HarmonyOS HTTP remote engine`,
  );
}

/**
 * Lists directory entries recursively for WebDAV or Cloud Drive profiles over `HarmonyBridge.harmonyHttpRequest`.
 */
export async function listHarmonyRemoteDirWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  subPath = '',
  maxDepth?: number | null,
): Promise<RemoteEntry[]> {
  const proto = profile.protocol;
  const effDepth =
    typeof maxDepth === 'number' && Number.isFinite(maxDepth)
      ? Math.max(0, Math.min(DEFAULT_MAX_REMOTE_DEPTH, Math.floor(maxDepth)))
      : DEFAULT_MAX_REMOTE_DEPTH;

  if (proto === 'webdav') {
    const dav = new HarmonyWebDavClient(profile, secret);
    return dav.listRecursive(subPath, effDepth);
  }
  if (proto === 'oneDrive') {
    const token = effectiveBearerToken(secret, 'OneDrive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://graph.microsoft.com/v1.0');
    const drivePrefix = profile.driveId?.trim()
      ? `/drives/${percentEncodeSegment(profile.driveId.trim())}/root`
      : '/me/drive/root';
    const rootFull = joinRemotePaths(profile.basePath || '', subPath);
    const results: RemoteEntry[] = [];
    const queue: Array<{ relDir: string; depth: number }> = [{ relDir: '', depth: 0 }];
    const visited = new Set<string>(['']);
    while (queue.length > 0 && results.length < MAX_REMOTE_ENTRIES) {
      const cur = queue.shift()!;
      if (cur.depth > effDepth) continue;
      const children = await oneDriveListOnce(
        apiBase,
        drivePrefix,
        joinRemotePaths(rootFull, cur.relDir),
        token,
        allowLoopback,
      );
      for (const ch of children) {
        if (results.length >= MAX_REMOTE_ENTRIES) break;
        const childRel = cur.relDir ? `${cur.relDir}/${ch.name}` : ch.name;
        results.push({ relPath: childRel, isDir: ch.isDir, size: ch.size, modifiedMs: ch.modifiedMs });
        if (ch.isDir && cur.depth < effDepth && !visited.has(childRel)) {
          visited.add(childRel);
          queue.push({ relDir: childRel, depth: cur.depth + 1 });
        }
      }
    }
    return results;
  }
  if (proto === 'dropbox') {
    const token = effectiveBearerToken(secret, 'Dropbox');
    const { rpcBase, allowLoopback } = dropboxEndpoints(profile);
    const rootDbx = dropboxPath(profile.basePath || '', subPath);
    const rootPrefixLower = rootDbx.toLowerCase();
    const listUrl = `${rpcBase}/files/list_folder`;
    validateHttpUrl(listUrl, !allowLoopback);
    let resp = await callHarmonyHttp({
      url: listUrl,
      method: 'POST',
      headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      bodyText: JSON.stringify({ path: rootDbx, recursive: true, include_deleted: false, limit: 1000 }),
    });
    if (!resp.ok) throw new Error(resp.error || `Dropbox list_folder 失败 (HTTP ${resp.status})`);
    let page = responseToJson(resp, 'Dropbox');
    const out: RemoteEntry[] = [];
    const seenCursors = new Set<string>();
    let pages = 0;

    while (pages < MAX_CLOUD_PAGES) {
      pages++;
      const entries = Array.isArray(page.entries) ? page.entries : [];
      for (const rawItem of entries) {
        if (out.length >= MAX_REMOTE_ENTRIES) break;
        if (!rawItem || typeof rawItem !== 'object') continue;
        const item = rawItem as Record<string, unknown>;
        const tag = typeof item['.tag'] === 'string' ? item['.tag'] : '';
        if (tag !== 'file' && tag !== 'folder') continue;
        const display =
          (typeof item.path_display === 'string' && item.path_display) ||
          (typeof item.path_lower === 'string' && item.path_lower) ||
          '';
        const lower = display.toLowerCase();
        const relRaw =
          rootPrefixLower && lower.startsWith(rootPrefixLower)
            ? display.slice(rootPrefixLower.length)
            : display;
        const rel = normalizeRemoteRelPath(relRaw);
        if (!rel) continue;
        if (rel.split('/').length - 1 > effDepth) continue;
        const isDir = tag === 'folder';
        out.push({
          relPath: rel,
          isDir,
          size: isDir ? 0 : Number(item.size) || 0,
          modifiedMs: parseTimestampMs(item.server_modified),
        });
      }
      const hasMore = Boolean(page.has_more);
      const cursor = typeof page.cursor === 'string' ? page.cursor : '';
      if (!hasMore || !cursor || seenCursors.has(cursor) || out.length >= MAX_REMOTE_ENTRIES) break;
      seenCursors.add(cursor);
      const contUrl = `${rpcBase}/files/list_folder/continue`;
      validateHttpUrl(contUrl, !allowLoopback);
      resp = await callHarmonyHttp({
        url: contUrl,
        method: 'POST',
        headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
        bodyText: JSON.stringify({ cursor }),
      });
      if (!resp.ok) throw new Error(resp.error || `Dropbox list_folder/continue 失败 (HTTP ${resp.status})`);
      page = responseToJson(resp, 'Dropbox');
    }
    return out;
  }
  if (proto === 'googleDrive') {
    const token = effectiveBearerToken(secret, 'Google Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://www.googleapis.com');
    const rootId = profile.driveId?.trim() || 'root';
    const full = joinRemotePaths(profile.basePath || '', subPath);
    const resolved = await gdriveResolvePath(apiBase, rootId, full, token, allowLoopback);
    if (!resolved) throw new Error(`Google Drive 目录不存在: ${full}`);
    const results: RemoteEntry[] = [];
    const queue: Array<{ id: string; relDir: string; depth: number }> = [
      { id: resolved.id, relDir: '', depth: 0 },
    ];
    const visited = new Set<string>([resolved.id]);
    while (queue.length > 0 && results.length < MAX_REMOTE_ENTRIES) {
      const cur = queue.shift()!;
      if (cur.depth > effDepth) continue;
      const q = `'${escapeGDriveQuery(cur.id)}' in parents and trashed = false`;
      let pageToken: string | undefined = undefined;
      const seenTokens = new Set<string>();
      let pages = 0;
      while (pages < MAX_CLOUD_PAGES) {
        pages++;
        const { items, nextPageToken } = await gdriveQueryFiles(
          apiBase,
          token,
          allowLoopback,
          q,
          500,
          pageToken,
        );
        for (const it of items) {
          if (results.length >= MAX_REMOTE_ENTRIES) break;
          const childRel = cur.relDir ? `${cur.relDir}/${it.name}` : it.name;
          results.push({ relPath: childRel, isDir: it.isDir, size: it.size, modifiedMs: it.modifiedMs });
          if (it.isDir && cur.depth < effDepth && !visited.has(it.id)) {
            visited.add(it.id);
            queue.push({ id: it.id, relDir: childRel, depth: cur.depth + 1 });
          }
        }
        if (!nextPageToken || seenTokens.has(nextPageToken) || results.length >= MAX_REMOTE_ENTRIES) break;
        seenTokens.add(nextPageToken);
        pageToken = nextPageToken;
      }
    }
    return results;
  }
  if (proto === 'aliyunDrive') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['openapi.alipan.com', 'openapi.aliyundrive.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.listRecursive(subPath, effDepth);
    }
    const token = effectiveBearerToken(secret, 'Aliyun Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://openapi.alipan.com');
    const driveId = await aliyunResolveDriveId(apiBase, profile, token, allowLoopback);
    const full = joinRemotePaths(profile.basePath || '', subPath);
    const resolved = await aliyunResolvePath(apiBase, driveId, full, token, allowLoopback);
    if (!resolved) throw new Error(`阿里云盘目录不存在: ${full}`);
    const results: RemoteEntry[] = [];
    const queue: Array<{ id: string; relDir: string; depth: number }> = [
      { id: resolved.id, relDir: '', depth: 0 },
    ];
    const visited = new Set<string>([resolved.id]);
    while (queue.length > 0 && results.length < MAX_REMOTE_ENTRIES) {
      const cur = queue.shift()!;
      if (cur.depth > effDepth) continue;
      const children = await aliyunListById(apiBase, driveId, cur.id, token, allowLoopback, 100, false);
      for (const it of children) {
        if (results.length >= MAX_REMOTE_ENTRIES) break;
        const childRel = cur.relDir ? `${cur.relDir}/${it.name}` : it.name;
        results.push({ relPath: childRel, isDir: it.isDir, size: it.size, modifiedMs: it.modifiedMs });
        if (it.isDir && cur.depth < effDepth && !visited.has(it.id)) {
          visited.add(it.id);
          queue.push({ id: it.id, relDir: childRel, depth: cur.depth + 1 });
        }
      }
    }
    return results;
  }
  if (proto === 'baiduNetdisk') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['pan.baidu.com', 'pcs.baidu.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.listRecursive(subPath, effDepth);
    }
    const token = effectiveBearerToken(secret, 'Baidu Netdisk');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://pan.baidu.com');
    const rootJoined = joinRemotePaths(profile.basePath || '', subPath);
    const results: RemoteEntry[] = [];
    const queue: Array<{ relDir: string; depth: number }> = [{ relDir: '', depth: 0 }];
    const visited = new Set<string>(['']);
    while (queue.length > 0 && results.length < MAX_REMOTE_ENTRIES) {
      const cur = queue.shift()!;
      if (cur.depth > effDepth) continue;
      const joined = joinRemotePaths(rootJoined, cur.relDir);
      const absDir = joined ? `/${joined}` : '/';
      const children = await baiduListDirOnce(apiBase, absDir, token, allowLoopback, 1000, false);
      for (const it of children) {
        if (results.length >= MAX_REMOTE_ENTRIES) break;
        const childRel = cur.relDir ? `${cur.relDir}/${it.name}` : it.name;
        results.push({ relPath: childRel, isDir: it.isDir, size: it.size, modifiedMs: it.modifiedMs });
        if (it.isDir && cur.depth < effDepth && !visited.has(childRel)) {
          visited.add(childRel);
          queue.push({ relDir: childRel, depth: cur.depth + 1 });
        }
      }
    }
    return results;
  }
  throw new Error(`当前鸿蒙 HTTP 远程引擎不支持协议 ${proto} / Unsupported protocol: ${proto}`);
}

/**
 * Downloads raw file bytes from WebDAV or Cloud Drive over `HarmonyBridge.harmonyHttpRequest`.
 */
export async function readHarmonyRemoteBytesWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  relPath: string,
): Promise<Uint8Array> {
  const proto = profile.protocol;
  if (proto === 'webdav') {
    const dav = new HarmonyWebDavClient(profile, secret);
    return dav.readBytes(relPath);
  }
  if (proto === 'oneDrive') {
    const token = effectiveBearerToken(secret, 'OneDrive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://graph.microsoft.com/v1.0');
    const drivePrefix = profile.driveId?.trim()
      ? `/drives/${percentEncodeSegment(profile.driveId.trim())}/root`
      : '/me/drive/root';
    const full = joinRemotePaths(profile.basePath || '', relPath);
    if (!full) throw new Error('OneDrive 文件路径不能为空 / OneDrive file path cannot be empty');
    const url = `${apiBase}${drivePrefix}:/${encodeUrlPathSegments(full)}:/content`;
    return downloadWithOptionalRedirect(url, { Authorization: `Bearer ${token}` }, allowLoopback, 'OneDrive');
  }
  if (proto === 'dropbox') {
    const token = effectiveBearerToken(secret, 'Dropbox');
    const { contentBase, allowLoopback } = dropboxEndpoints(profile);
    const dbxPath = dropboxPath(profile.basePath || '', relPath);
    if (!dbxPath) throw new Error('Dropbox 下载路径不能为空 / Dropbox file path cannot be empty');
    const url = `${contentBase}/files/download`;
    validateHttpUrl(url, !allowLoopback);
    const resp = await callHarmonyHttp({
      url,
      method: 'POST',
      headers: {
        Authorization: `Bearer ${token}`,
        'Dropbox-API-Arg': encodeDropboxApiArg({ path: dbxPath }),
      },
    });
    if (!resp.ok) throw new Error(resp.error || `Dropbox 下载失败 (HTTP ${resp.status})`);
    return responseToBytes(resp);
  }
  if (proto === 'googleDrive') {
    const token = effectiveBearerToken(secret, 'Google Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://www.googleapis.com');
    const rootId = profile.driveId?.trim() || 'root';
    const full = joinRemotePaths(profile.basePath || '', relPath);
    const resolved = await gdriveResolvePath(apiBase, rootId, full, token, allowLoopback);
    if (!resolved || resolved.isDir) {
      throw new Error(`Google Drive 文件不存在: ${full}`);
    }
    const url = `${apiBase}/drive/v3/files/${percentEncodeSegment(resolved.id)}?alt=media&supportsAllDrives=true`;
    return downloadWithOptionalRedirect(url, { Authorization: `Bearer ${token}` }, allowLoopback, 'Google Drive');
  }
  if (proto === 'aliyunDrive') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['openapi.alipan.com', 'openapi.aliyundrive.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.readBytes(relPath);
    }
    const token = effectiveBearerToken(secret, 'Aliyun Drive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://openapi.alipan.com');
    const driveId = await aliyunResolveDriveId(apiBase, profile, token, allowLoopback);
    const full = joinRemotePaths(profile.basePath || '', relPath);
    const resolved = await aliyunResolvePath(apiBase, driveId, full, token, allowLoopback);
    if (!resolved || resolved.isDir) {
      throw new Error(`阿里云盘文件不存在: ${full}`);
    }
    const val = await aliyunPost(
      apiBase,
      '/adrive/v1.0/openFile/getDownloadUrl',
      { drive_id: driveId, file_id: resolved.id },
      token,
      allowLoopback,
      'getDownloadUrl',
    );
    const dlUrl = typeof val.url === 'string' ? val.url : '';
    if (!dlUrl) throw new Error('阿里云盘未返回有效下载地址 / Missing download URL');
    return downloadWithOptionalRedirect(dlUrl, {}, allowLoopback, 'Aliyun Drive');
  }
  if (proto === 'baiduNetdisk') {
    if (shouldUseCloudWebDavBridge(profile, secret, ['pan.baidu.com', 'pcs.baidu.com'])) {
      const dav = new HarmonyWebDavClient(profile, secret);
      return dav.readBytes(relPath);
    }
    const token = effectiveBearerToken(secret, 'Baidu Netdisk');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://pan.baidu.com');
    const full = joinRemotePaths(profile.basePath || '', relPath);
    const lastSlash = full.lastIndexOf('/');
    const parentRel = lastSlash >= 0 ? full.slice(0, lastSlash) : '';
    const fileName = lastSlash >= 0 ? full.slice(lastSlash + 1) : full;
    if (!fileName) throw new Error('百度网盘下载路径不能为空');
    const parentAbs = parentRel ? `/${parentRel}` : '/';
    const siblings = await baiduListDirOnce(apiBase, parentAbs, token, allowLoopback, 1000, false);
    const match = siblings.find((s) => s.name === fileName);
    if (!match || match.isDir) {
      throw new Error(`百度网盘文件不存在: /${full}`);
    }
    const metaParams = new URLSearchParams({
      method: 'filemetas',
      fsids: `[${match.fsId}]`,
      dlink: '1',
      access_token: token,
    });
    const metaUrl = `${apiBase}/rest/2.0/xpan/multimedia?${metaParams.toString()}`;
    validateHttpUrl(metaUrl, !allowLoopback);
    const metaResp = await callHarmonyHttp({ url: metaUrl, method: 'GET' });
    if (!metaResp.ok) throw new Error(metaResp.error || `百度网盘 filemetas 失败 (HTTP ${metaResp.status})`);
    const metaJson = responseToJson(metaResp, 'Baidu Netdisk filemetas');
    const list = Array.isArray(metaJson.list) ? metaJson.list : [];
    const firstItem = list[0] && typeof list[0] === 'object' ? (list[0] as Record<string, unknown>) : null;
    const dlink = firstItem && typeof firstItem.dlink === 'string' ? firstItem.dlink : '';
    if (!dlink) throw new Error('百度网盘未返回 dlink 下载地址');
    const sep = dlink.includes('?') ? '&' : '?';
    const authedDlink = `${dlink}${sep}access_token=${encodeURIComponent(token)}`;
    return downloadWithOptionalRedirect(authedDlink, {}, allowLoopback, 'Baidu Netdisk');
  }
  throw new Error(`当前鸿蒙 HTTP 远程引擎不支持协议 ${proto} / Unsupported protocol: ${proto}`);
}

/**
 * Uploads raw file bytes to WebDAV (or supported Cloud Drive REST endpoints) over `HarmonyBridge.harmonyHttpRequest`.
 */
export async function writeHarmonyRemoteBytesWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  relPath: string,
  bytes: Uint8Array,
): Promise<void> {
  const proto = profile.protocol;
  if (proto === 'webdav') {
    const dav = new HarmonyWebDavClient(profile, secret);
    return dav.writeBytes(relPath, bytes);
  }
  if (proto === 'oneDrive') {
    const token = effectiveBearerToken(secret, 'OneDrive');
    const { apiBase, allowLoopback } = resolveApiBase(profile, 'https://graph.microsoft.com/v1.0');
    const drivePrefix = profile.driveId?.trim()
      ? `/drives/${percentEncodeSegment(profile.driveId.trim())}/root`
      : '/me/drive/root';
    const full = joinRemotePaths(profile.basePath || '', relPath);
    if (!full) throw new Error('OneDrive 上传路径不能为空');
    const url = `${apiBase}${drivePrefix}:/${encodeUrlPathSegments(full)}:/content`;
    validateHttpUrl(url, !allowLoopback);
    const resp = await callHarmonyHttp({
      url,
      method: 'PUT',
      headers: {
        Authorization: `Bearer ${token}`,
        'Content-Type': 'application/octet-stream',
      },
      bodyBase64: bytesToBase64(bytes),
    });
    if (!resp.ok) throw new Error(resp.error || `OneDrive 上传失败 (HTTP ${resp.status})`);
    return;
  }
  if (proto === 'dropbox') {
    const token = effectiveBearerToken(secret, 'Dropbox');
    const { contentBase, allowLoopback } = dropboxEndpoints(profile);
    const dbxPath = dropboxPath(profile.basePath || '', relPath);
    if (!dbxPath) throw new Error('Dropbox 上传路径不能为空');
    const url = `${contentBase}/files/upload`;
    validateHttpUrl(url, !allowLoopback);
    const resp = await callHarmonyHttp({
      url,
      method: 'POST',
      headers: {
        Authorization: `Bearer ${token}`,
        'Content-Type': 'application/octet-stream',
        'Dropbox-API-Arg': encodeDropboxApiArg({
          path: dbxPath,
          mode: 'overwrite',
          autorename: false,
          mute: true,
        }),
      },
      bodyBase64: bytesToBase64(bytes),
    });
    if (!resp.ok) throw new Error(resp.error || `Dropbox 上传失败 (HTTP ${resp.status})`);
    return;
  }
  if (
    (proto === 'aliyunDrive' &&
      shouldUseCloudWebDavBridge(profile, secret, ['openapi.alipan.com', 'openapi.aliyundrive.com'])) ||
    (proto === 'baiduNetdisk' &&
      shouldUseCloudWebDavBridge(profile, secret, ['pan.baidu.com', 'pcs.baidu.com']))
  ) {
    const dav = new HarmonyWebDavClient(profile, secret);
    return dav.writeBytes(relPath, bytes);
  }
  throw new Error(
    `当前鸿蒙 HTTP 远程引擎仅支持 WebDAV / OneDrive / Dropbox 直接写入 / Direct upload not supported for ${proto}`,
  );
}

/**
 * Deletes a WebDAV remote file or collection via `DELETE`.
 */
export async function deleteHarmonyRemotePathWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  relPath: string,
  isDir = false,
): Promise<void> {
  if (profile.protocol !== 'webdav') {
    throw new Error(`删除操作仅在 WebDAV 桥接模式下可用 / Delete requires WebDAV protocol`);
  }
  const dav = new HarmonyWebDavClient(profile, secret);
  return dav.deletePath(relPath, isDir);
}

/**
 * Creates a WebDAV collection via `MKCOL`.
 */
export async function createHarmonyRemoteDirWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  relPath: string,
): Promise<void> {
  if (profile.protocol !== 'webdav') {
    throw new Error(`创建目录仅在 WebDAV 桥接模式下可用 / MKCOL requires WebDAV protocol`);
  }
  const dav = new HarmonyWebDavClient(profile, secret);
  return dav.createDir(relPath);
}

/**
 * Moves or renames a WebDAV resource via `MOVE`.
 */
export async function moveHarmonyRemotePathWeb(
  profile: RemoteProfile,
  secret: RemoteSecret,
  oldPath: string,
  newPath: string,
): Promise<void> {
  if (profile.protocol !== 'webdav') {
    throw new Error(`移动/重命名仅在 WebDAV 桥接模式下可用 / MOVE requires WebDAV protocol`);
  }
  const dav = new HarmonyWebDavClient(profile, secret);
  return dav.movePath(oldPath, newPath);
}
