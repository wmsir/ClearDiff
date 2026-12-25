import type {
  AlignedDiffRow,
  DemoPathsDto,
  DiffBoundingBox,
  DiffHunkSummary,
  DiffRowKind,
  DuplicateGroup,
  FolderCompareOptions,
  FolderCompareResult,
  FolderDiffStatus,
  FolderEntryNode,
  FolderMergeAction,
  FolderMergeEntry,
  FolderMergePlan,
  FolderMergeReport,
  FolderMergeStats,
  FolderMergeStatus,
  GitBlameLine,
  GitChangedFile,
  GitCommitInfo,
  GitCompareResult,
  GitCompareStats,
  GitConflictStages,
  GitRepoInfo,
  GitStashInfo,
  GitStatusEntry,
  HexBytePatch,
  HexDiffRange,
  HexPageResult,
  HexScanSummary,
  ImageCompareResult,
  ImageMetadataCompare,
  ImageMetadataDto,
  InlineSpan,
  MergeHunk,
  MetadataRow,
  SessionKind,
  SessionStoreData,
  SyncActionItem,
  SyncActionKind,
  SyncExecutionReport,
  SyncPlan,
  SyncPreset,
  TableAlignedRow,
  TableCellDiff,
  TableCellEdit,
  TableColumnInfo,
  TableCompareOptions,
  TableCompareResult,
  TextDiffOptions,
  TextDiffResult,
  TextFileDocument,
  TextFileStats,
  ThreeWayMergeResult,
} from './types';
import { htmlLangTag, t, tr as trWeb } from '../i18n';
import { annotateMovedBlocks } from '../utils/movedBlocks';
import {
  documentExtractionNote,
  documentKindFromPath,
  extractDocumentFromBytes,
} from '../utils/documentText';
import { detectLanguage } from '../utils/format';
import { compileSafeRegex, matchGlobLinear } from '../utils/safeRegex';
import {
  extractZipEntry,
  isXlsxPath,
  isZipArchivePath,
  parseXlsxSheet,
  parseZipIndex,
  type ZipArchiveIndex,
} from './zipXlsxWeb';

export { detectLanguage };

export function isHarmonyCancelError(err: unknown): boolean {
  if (!err) return false;
  const code =
    typeof err === 'object' && err !== null && 'code' in err
      ? String((err as { code?: unknown }).code ?? '')
      : '';
  const msg = err instanceof Error ? err.message : String(err);
  return (
    code === '13900042' ||
    code === '14000011' ||
    /\b(cancel(?:led|ed)?|user[_\s-]*cancel|aborted)\b/i.test(msg) ||
    /已取消|用户取消/.test(msg)
  );
}

function guessMimeFromPath(path: string): string {
  const ext = (path.split('.').pop() || '').toLowerCase();
  if (ext === 'html' || ext === 'htm') return 'text/html;charset=utf-8';
  if (ext === 'csv') return 'text/csv;charset=utf-8';
  if (ext === 'json') return 'application/json;charset=utf-8';
  if (ext === 'xml' || ext === 'svg') return 'application/xml;charset=utf-8';
  if (ext === 'bin' || ext === 'dat') return 'application/octet-stream';
  return 'text/plain;charset=utf-8';
}

function triggerBrowserBlobDownload(
  filename: string,
  bytes: Uint8Array,
  mime = 'application/octet-stream',
): boolean {
  if (
    typeof document === 'undefined' ||
    typeof Blob === 'undefined' ||
    typeof URL === 'undefined' ||
    typeof URL.createObjectURL !== 'function'
  ) {
    return false;
  }
  const cleanName = filename.split(/[\\/]/).pop() || 'cleardiff.txt';
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const blob = new Blob([copy], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = cleanName;
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  if (typeof window !== 'undefined' && typeof window.setTimeout === 'function') {
    window.setTimeout(() => URL.revokeObjectURL(url), 5000);
  } else {
    setTimeout(() => URL.revokeObjectURL(url), 5000);
  }
  return true;
}

export interface HarmonyBridgeApi {
  getPlatform(): string;
  getAppVersion(): string;
  isSystemDarkMode?(): boolean;
  getSystemLanguage?(): string;
  readPrivacyAccepted?(): boolean;
  revokePrivacyConsent?(): boolean;
  consumePendingOpenPayloadJson?(): string;
  consumePendingOpenFile?(): string;
  readStorage(): string;
  writeStorage(json: string): boolean;
  pickFile(title: string): Promise<string>;
  pickFolder(title: string): Promise<string>;
  saveFile(filename: string, contentBase64: string, mimeType: string): Promise<string>;
  readFileBase64(uriOrPath: string): Promise<string>;
  statFileJson?(uriOrPath: string): Promise<string>;
  readFileSliceBase64?(uriOrPath: string, offset: number, length: number): Promise<string>;
  writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean>;
  /** In-place byte patch (no truncation). patchesJson = JSON [{offset:number, bytesBase64:string}] */
  patchFileBytes?(uriOrPath: string, patchesJson: string): Promise<boolean>;
  listDirectoryJson(dirPath: string): Promise<string>;
  copyFile(srcPath: string, dstPath: string): Promise<boolean>;
  deletePath(targetPath: string): Promise<boolean>;
  renamePath?(srcPath: string, newName: string): Promise<string>;
  createDir?(parentPath: string, dirName: string): Promise<string>;
  touchPath?(targetPath: string, timestampMs: number): Promise<boolean>;
  openExternalUrl(url: string): Promise<boolean>;
  setHasUnsavedChanges?(dirty: boolean): Promise<void> | void;
  setWindowTitle?(title: string): Promise<void> | void;
  windowAction(action: string): Promise<void>;
  exitApp?(): Promise<void>;
  readClipboardText?(): Promise<string>;
  writeClipboardText?(text: string): Promise<boolean>;
}

declare global {
  interface Window {
    __CLEARDIFF_HARMONY__?: HarmonyBridgeApi;
  }
}

export function getHarmonyBridge(): HarmonyBridgeApi | null {
  return typeof window !== 'undefined' && window.__CLEARDIFF_HARMONY__
    ? window.__CLEARDIFF_HARMONY__
    : null;
}

// Built-in virtual demo filesystem for HarmonyOS / Web instant preview
const DEMO_FILES = new Map<string, Uint8Array>();
const DEMO_MTIMES = new Map<string, number>();
let demoSeeded = false;

function encUtf8(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}

function decUtf8(bytes: Uint8Array): string {
  return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
}

function bytesToBase64(bytes: Uint8Array): string {
  // 30,720 bytes (multiple of 3) avoids base64 padding seams, call-stack spread limits,
  // and quadratic binary string growth for large files.
  const CHUNK = 30720;
  if (bytes.length === 0) return '';
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += CHUNK) {
    const end = Math.min(bytes.length, i + CHUNK);
    let bin = '';
    for (let j = i; j < end; j++) {
      bin += String.fromCharCode(bytes[j]);
    }
    parts.push(btoa(bin));
  }
  return parts.join('');
}

function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

function makeDemoImageDataUrl(variant: 'left' | 'right'): string {
  const canvas = document.createElement('canvas');
  canvas.width = 320;
  canvas.height = 200;
  const ctx = canvas.getContext('2d');
  if (!ctx) return '';
  const grad = ctx.createLinearGradient(0, 0, 320, 200);
  grad.addColorStop(0, '#1c223a');
  grad.addColorStop(1, '#31426e');
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, 320, 200);

  ctx.fillStyle = '#262e44';
  ctx.fillRect(0, 0, 320, 32);
  ctx.fillStyle = '#dfe7ff';
  ctx.font = 'bold 13px sans-serif';
  ctx.fillText(variant === 'left' ? 'ClearDiff UI v1.0' : 'ClearDiff UI v1.1', 14, 21);

  ctx.fillStyle = '#345cc6';
  ctx.fillRect(20, 52, 120, 118);

  ctx.fillStyle = variant === 'left' ? '#38946c' : '#dc4a58';
  ctx.fillRect(170, 52, 126, 118);

  if (variant === 'right') {
    ctx.fillStyle = '#facc15';
    ctx.beginPath();
    ctx.arc(235, 110, 24, 0, Math.PI * 2);
    ctx.fill();
  }
  return canvas.toDataURL('image/png');
}

function ensureDemoSeeded(): void {
  if (demoSeeded) return;
  const now = Date.now();
  const put = (path: string, content: string | Uint8Array, deltaMs = 0) => {
    DEMO_FILES.set(path, typeof content === 'string' ? encUtf8(content) : content);
    DEMO_MTIMES.set(path, now + deltaMs);
  };

  put('demo://release-v1.0/README.md', '# ClearDiff Demo Release v1.0\n\nCore modules stable.\n', -60000);
  put('demo://release-v1.1/README.md', '# ClearDiff Demo Release v1.1\n\nCore modules stable.\nAdded HarmonyOS PC & 3-Way Merge.\n', 0);
  put('demo://release-v1.0/config/app.toml', '[server]\nhost = "0.0.0.0"\nport = 8080\nworkers = 4\ntimeout_ms = 3000\n', -60000);
  put('demo://release-v1.1/config/app.toml', '[server]\nhost = "0.0.0.0"\nport = 9090\nworkers = 8\ntimeout_ms = 5000\ntls = true\n', 0);
  put('demo://release-v1.0/src/common.ts', "export const APP_NAME = 'ClearDiff';\nexport const MAX_RETRIES = 3;\n", -60000);
  put('demo://release-v1.1/src/common.ts', "export const APP_NAME = 'ClearDiff';\nexport const MAX_RETRIES = 3;\n", -60000);
  put('demo://release-v1.0/src/legacy_adapter.ts', '// Deprecated legacy v1 adapter\nexport function connectLegacy() { return true; }\n', -60000);
  put('demo://release-v1.1/src/harmony_bridge.ts', "// New HarmonyOS 5 PC Bridge\nexport function connectHarmony() { return 'harmonyos-pc'; }\n", 0);
  // 3-Way Folder Merge demo branch (left = hotfix, base = v1.0, right = v1.1)
  put('demo://release-v1.0-hotfix/README.md', '# ClearDiff Demo Release v1.0 (Hotfix)\n\nCore modules stable.\n', -30000);
  put('demo://release-v1.0-hotfix/config/app.toml', '[server]\nhost = "127.0.0.1"\nport = 8080\nworkers = 4\ntimeout_ms = 3000\n', -30000);
  put('demo://release-v1.0-hotfix/src/common.ts', "export const APP_NAME = 'ClearDiff';\nexport const MAX_RETRIES = 5;\n", -30000);
  put('demo://release-v1.0-hotfix/src/legacy_adapter.ts', '// Deprecated legacy v1 adapter\nexport function connectLegacy() { return true; }\n', -60000);
  put('demo://release-v1.0-hotfix/src/hotfix_patch.ts', '// Security hotfix\nexport const HOTFIX = true;\n', -15000);

  put(
    'demo://text/service_v1.ts',
    `// Payment Gateway Service v1.0
export interface ChargeRequest {
  orderId: string;
  amountCents: number;
  currency: 'CNY' | 'USD';
}

export async function processPayment(req: ChargeRequest): Promise<boolean> {
  const timeoutMs = 3000;
  console.log('Charging order:', req.orderId);
  if (req.amountCents <= 0) {
    throw new Error('Invalid amount');
  }
  const endpoint = 'https://api.v1.fwpt.cn/pay';
  const res = await fetch(endpoint, {
    method: 'POST',
    body: JSON.stringify(req),
  });
  return res.ok;
}`,
  );
  put(
    'demo://text/service_v2.ts',
    `// Payment Gateway Service v2.0 (Idempotent + Audit)
export interface ChargeRequest {
  orderId: string;
  amountCents: number;
  currency: 'CNY' | 'USD' | 'EUR';
  idempotencyKey: string;
}

export async function processPayment(req: ChargeRequest): Promise<boolean> {
  const timeoutMs = 5000;
  console.info('[Audit] Charging order:', req.orderId, req.idempotencyKey);
  if (req.amountCents <= 0) {
    throw new Error('Amount must be positive');
  }
  const endpoint = 'https://api.v2.fwpt.cn/pay/charge';
  const res = await fetch(endpoint, {
    method: 'POST',
    headers: { 'X-Idempotency-Key': req.idempotencyKey },
    body: JSON.stringify(req),
  });
  return res.status === 200 || res.status === 201;
}`,
  );

  put(
    'demo://merge/config.base.json',
    `{
  "service": "order-engine",
  "port": 8080,
  "maxConnections": 100,
  "cache": {
    "enabled": true,
    "ttlSeconds": 60
  },
  "logLevel": "info"
}`,
  );
  put(
    'demo://merge/config.left.json',
    `{
  "service": "order-engine-cn",
  "port": 8080,
  "maxConnections": 250,
  "cache": {
    "enabled": true,
    "ttlSeconds": 60
  },
  "logLevel": "info"
}`,
  );
  put(
    'demo://merge/config.right.json',
    `{
  "service": "order-engine",
  "port": 8080,
  "maxConnections": 500,
  "cache": {
    "enabled": true,
    "ttlSeconds": 180
  },
  "logLevel": "warn"
}`,
  );

  put(
    'demo://table/pricing_q3.csv',
    `SKU,Product,Category,Price,Stock,Region
CD-101,ClearDiff Standard,Desktop,199.00,500,CN
CD-102,ClearDiff Pro,Desktop,399.00,320,Global
CD-103,Pacer Enterprise,Database,899.00,120,CN
CD-104,Legacy Sync CLI,Tools,99.00,40,CN
CD-105,XyNote Pro,Productivity,129.00,980,Global`,
  );
  put(
    'demo://table/pricing_q4.csv',
    `SKU,Product,Category,Price,Stock,Region
CD-102,ClearDiff Pro,Desktop,399.00,450,Global
CD-101,ClearDiff Standard,Desktop,199.00,500,CN
CD-103,Pacer Enterprise,Database,949.00,180,Global
CD-105,XyNote Pro,Productivity,129.00,1200,Global
CD-106,ClearDiff HarmonyOS PC,Desktop,299.00,600,CN`,
  );

  const b1 = new Uint8Array(256);
  const hdr = encUtf8('CDIFF\x00\x01\x00HEADER_V1_2026\x00\x00');
  b1.set(hdr, 0);
  for (let i = hdr.length; i < 240; i++) b1[i] = (i * 3 + 7) & 0xff;
  b1.set([0xde, 0xad, 0xbe, 0xef], 240);
  b1.set(encUtf8('END_OF_IMAGE'), 244);
  const b2 = new Uint8Array(266);
  b2.set(b1, 0);
  b2[6] = 0x02;
  b2[16] = 0x32;
  b2[48] = 0xff;
  b2[49] = 0xfe;
  b2[96] = 0x42;
  b2.set(encUtf8('_SIGNED_OK'), 256);
  put('demo://hex/firmware_v1.bin', b1);
  put('demo://hex/firmware_v2.bin', b2);

  put(
    'demo://patch/service.patch',
    `--- a/service_v1.ts
+++ b/service_v2.ts
@@ -1,19 +1,21 @@
-// Payment Gateway Service v1.0
+// Payment Gateway Service v2.0 (Idempotent + Audit)
 export interface ChargeRequest {
   orderId: string;
   amountCents: number;
-  currency: 'CNY' | 'USD';
+  currency: 'CNY' | 'USD' | 'EUR';
+  idempotencyKey: string;
 }
 
 export async function processPayment(req: ChargeRequest): Promise<boolean> {
-  const timeoutMs = 3000;
-  console.log('Charging order:', req.orderId);
+  const timeoutMs = 5000;
+  console.info('[Audit] Charging order:', req.orderId, req.idempotencyKey);
   if (req.amountCents <= 0) {
-    throw new Error('Invalid amount');
+    throw new Error('Amount must be positive');
   }
-  const endpoint = 'https://api.v1.fwpt.cn/pay';
+  const endpoint = 'https://api.v2.fwpt.cn/pay/charge';
   const res = await fetch(endpoint, {
     method: 'POST',
+    headers: { 'X-Idempotency-Key': req.idempotencyKey },
     body: JSON.stringify(req),
   });
-  return res.ok;
+  return res.status === 200 || res.status === 201;
 }
`,
  );

  demoSeeded = true;
}

export function getWebDemoPaths(): DemoPathsDto {
  ensureDemoSeeded();
  return {
    folderLeft: 'demo://release-v1.0',
    folderRight: 'demo://release-v1.1',
    textLeft: 'demo://text/service_v1.ts',
    textRight: 'demo://text/service_v2.ts',
    mergeLeft: 'demo://merge/config.left.json',
    mergeBase: 'demo://merge/config.base.json',
    mergeRight: 'demo://merge/config.right.json',
    mergeOutput: 'demo://merge/config.merged.json',
    tableLeft: 'demo://table/pricing_q3.csv',
    tableRight: 'demo://table/pricing_q4.csv',
    hexLeft: 'demo://hex/firmware_v1.bin',
    hexRight: 'demo://hex/firmware_v2.bin',
    imageLeft: 'demo://images/ui_before.png',
    imageRight: 'demo://images/ui_after.png',
    gitRepo: 'demo://git/cleardiff-demo',
  };
}

// ---------- Large-file helpers (stat / slice reads / friendly errors) ----------

/** Max bytes the native layer can return in one full read */
const FULL_READ_LIMIT_BYTES = 64 * 1024 * 1024;
/** Files above this size are compared / scanned in chunks instead of a full read */
const LARGE_FILE_THRESHOLD_BYTES = 16 * 1024 * 1024;
/** Chunk size for slice reads (native slice cap is 2 MB) */
const SLICE_CHUNK_BYTES = 2 * 1024 * 1024;

const MSG_CANNOT_READ_FILE =
  '无法读取文件，可能已被移动或访问授权已失效，请重新选择该文件 / Cannot read the file — it may have been moved or access has expired; please re-select it';
export const FOLDER_DETAIL_UNREADABLE = '无法读取，未能比较内容 / Unreadable — content not compared';

function formatMbWeb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function tooLargeForFullReadMessage(bytes: number): string {
  const mb = formatMbWeb(bytes);
  return `文件过大（${mb}），超出文本/表格/图片对比上限 64 MB，请改用十六进制对比 / File too large (${mb}) — exceeds the 64 MB limit for text/table/image compare; please use Hex Compare`;
}

/** Keep already-bilingual messages; replace raw/technical ones with a friendly bilingual message */
function friendlyReadError(err: unknown): Error {
  const msg = err instanceof Error ? err.message : String(err ?? '');
  if (err instanceof Error && err.name === 'AbortError') return err;
  if (msg.includes(' / ')) return err instanceof Error ? err : new Error(msg);
  return new Error(MSG_CANNOT_READ_FILE);
}

interface WebFileStat {
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

function isNativeFsPath(path: string): boolean {
  return Boolean(path) && !path.startsWith('demo://') && !path.startsWith('git::') && !path.includes('!/');
}

/** True when the native layer can stat + slice-read this path */
function canSliceReadWeb(path: string): boolean {
  const harmony = getHarmonyBridge();
  return Boolean(
    harmony &&
      isNativeFsPath(path) &&
      typeof harmony.statFileJson === 'function' &&
      typeof harmony.readFileSliceBase64 === 'function',
  );
}

/**
 * Stat a file. Returns null when stat is unavailable for this path (virtual paths, no native support).
 * strict=true rethrows native stat failures as a friendly error; otherwise failures return null.
 */
async function statFileWeb(path: string, strict = false): Promise<WebFileStat | null> {
  ensureDemoSeeded();
  if (DEMO_FILES.has(path)) {
    return { size: DEMO_FILES.get(path)!.length, modifiedMs: DEMO_MTIMES.get(path) ?? 0, isDir: false };
  }
  const harmony = getHarmonyBridge();
  if (!harmony || !isNativeFsPath(path) || typeof harmony.statFileJson !== 'function') return null;
  try {
    const raw = await harmony.statFileJson(path);
    const parsed = JSON.parse(raw || '{}') as Partial<WebFileStat>;
    return {
      size: Number(parsed.size) || 0,
      modifiedMs: Number(parsed.modifiedMs) || 0,
      isDir: Boolean(parsed.isDir),
    };
  } catch (err) {
    if (strict) throw friendlyReadError(err);
    return null;
  }
}

/** Throws the friendly too-large message before attempting a full read; returns stat when available */
async function assertFullReadableWeb(path: string): Promise<WebFileStat | null> {
  const st = await statFileWeb(path);
  if (st && !st.isDir && st.size > FULL_READ_LIMIT_BYTES) {
    throw new Error(tooLargeForFullReadMessage(st.size));
  }
  return st;
}

async function readSliceNativeWeb(path: string, offset: number, length: number): Promise<Uint8Array> {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.readFileSliceBase64 !== 'function') {
    throw new Error(MSG_CANNOT_READ_FILE);
  }
  const out = new Uint8Array(length);
  let filled = 0;
  while (filled < length) {
    const want = Math.min(SLICE_CHUNK_BYTES, length - filled);
    let b64: string;
    try {
      b64 = await harmony.readFileSliceBase64(path, offset + filled, want);
    } catch (err) {
      throw friendlyReadError(err);
    }
    const part = b64 ? base64ToBytes(b64) : new Uint8Array();
    if (part.length === 0) break;
    out.set(part.subarray(0, Math.min(part.length, length - filled)), filled);
    filled += part.length;
    if (part.length < want) break;
  }
  return filled === length ? out : out.subarray(0, filled);
}

interface ByteSourceWeb {
  size: number;
  read(offset: number, length: number): Promise<Uint8Array>;
}

/**
 * Open a random-access byte source. Large native files (or preferSlice) are read lazily in slices;
 * everything else is read fully once. Errors are surfaced (never converted into empty data).
 */
async function openByteSourceWeb(path: string, preferSlice = false): Promise<ByteSourceWeb> {
  if (canSliceReadWeb(path)) {
    const st = await statFileWeb(path, true);
    const size = st ? st.size : 0;
    if (preferSlice || size > LARGE_FILE_THRESHOLD_BYTES) {
      return {
        size,
        read: (offset: number, length: number) => {
          const len = Math.max(0, Math.min(length, size - offset));
          return len > 0 ? readSliceNativeWeb(path, offset, len) : Promise.resolve(new Uint8Array());
        },
      };
    }
  }
  let bytes: Uint8Array;
  try {
    bytes = await readRawBytesWeb(path);
  } catch (err) {
    throw friendlyReadError(err);
  }
  return {
    size: bytes.length,
    read: async (offset: number, length: number) => bytes.subarray(offset, Math.min(offset + length, bytes.length)),
  };
}

/** Chunked equality check with early exit on the first mismatch */
async function compareFilesChunkedWeb(leftPath: string, rightPath: string, signal?: AbortSignal): Promise<boolean> {
  const [ls, rs] = await Promise.all([openByteSourceWeb(leftPath, true), openByteSourceWeb(rightPath, true)]);
  if (ls.size !== rs.size) return false;
  for (let off = 0; off < ls.size; off += SLICE_CHUNK_BYTES) {
    if (signal?.aborted) throw createAbortError();
    const [a, b] = await Promise.all([ls.read(off, SLICE_CHUNK_BYTES), rs.read(off, SLICE_CHUNK_BYTES)]);
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) return false;
    }
    if (a.length === 0) break;
  }
  return true;
}

interface ZipCacheEntry {
  promise: Promise<ZipArchiveIndex>;
  size: number | null;
  checkedAt: number;
}

const ZIP_INDEX_CACHE = new Map<string, ZipCacheEntry>();
const MAX_CACHED_ZIPS = 8;
const ZIP_REVALIDATE_MS = 2000;

async function loadZipIndexWeb(archivePath: string): Promise<ZipArchiveIndex> {
  const cached = ZIP_INDEX_CACHE.get(archivePath);
  if (cached) {
    // Cheap staleness check (size only) at most every ZIP_REVALIDATE_MS, without re-reading the archive
    const now = Date.now();
    if (cached.size != null && now - cached.checkedAt > ZIP_REVALIDATE_MS) {
      cached.checkedAt = now;
      const st = await statFileWeb(archivePath);
      if (st && st.size !== cached.size && ZIP_INDEX_CACHE.get(archivePath) === cached) {
        ZIP_INDEX_CACHE.delete(archivePath);
        return loadZipIndexWeb(archivePath);
      }
    }
    // LRU refresh
    ZIP_INDEX_CACHE.delete(archivePath);
    ZIP_INDEX_CACHE.set(archivePath, cached);
    return cached.promise;
  }
  const entry: ZipCacheEntry = { promise: Promise.resolve(null as unknown as ZipArchiveIndex), size: null, checkedAt: Date.now() };
  entry.promise = (async () => {
    const bytes = await readRawBytesWeb(archivePath);
    entry.size = bytes.byteLength;
    entry.checkedAt = Date.now();
    return parseZipIndex(bytes);
  })();
  while (ZIP_INDEX_CACHE.size >= MAX_CACHED_ZIPS) {
    const oldest = ZIP_INDEX_CACHE.keys().next().value;
    if (oldest === undefined) break;
    ZIP_INDEX_CACHE.delete(oldest);
  }
  ZIP_INDEX_CACHE.set(archivePath, entry);
  entry.promise.catch(() => {
    if (ZIP_INDEX_CACHE.get(archivePath) === entry) ZIP_INDEX_CACHE.delete(archivePath);
  });
  return entry.promise;
}

export async function readRawBytesWeb(path: string): Promise<Uint8Array> {
  ensureDemoSeeded();
  const bangIdx = path.indexOf('!/');
  if (bangIdx > 0) {
    const archivePath = path.slice(0, bangIdx);
    const innerRel = path.slice(bangIdx + 2);
    const idx = await loadZipIndexWeb(archivePath);
    return extractZipEntry(idx, innerRel);
  }
  if (path.startsWith('git::')) {
    const rest = path.slice('git::'.length);
    const first = rest.indexOf('::');
    const second = first >= 0 ? rest.indexOf('::', first + 2) : -1;
    if (first > 0 && second > first + 2) {
      const repoRoot = rest.slice(0, first);
      const gitRef = rest.slice(first + 2, second);
      const relPath = rest.slice(second + 2);
      const doc = readGitFileContentWeb(repoRoot, gitRef, relPath);
      return encUtf8(doc.content);
    }
  }
  if (DEMO_FILES.has(path)) {
    return DEMO_FILES.get(path)!;
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    let b64: string;
    try {
      b64 = await harmony.readFileBase64(path);
    } catch (err) {
      throw friendlyReadError(err);
    }
    if (typeof b64 === 'string') return b64 ? base64ToBytes(b64) : new Uint8Array();
  }
  throw new Error(`无法读取文件 / Cannot read the file: ${path}`);
}

export async function writeRawBytesWeb(
  path: string,
  bytes: Uint8Array,
  allowSaveAsFallback = true,
): Promise<string> {
  ensureDemoSeeded();
  if (path.startsWith('demo://')) {
    DEMO_FILES.set(path, bytes);
    DEMO_MTIMES.set(path, Date.now());
    return path;
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const b64 = bytesToBase64(bytes);
    let writeErr: unknown = null;
    let ok = false;
    try {
      ok = await harmony.writeFileBase64(path, b64);
    } catch (err) {
      writeErr = err;
    }
    if (ok) return path;
    const writeErrMsg = writeErr instanceof Error ? writeErr.message : writeErr ? String(writeErr) : '';
    const isTooLarge = bytes.byteLength > FULL_READ_LIMIT_BYTES || /64\s*MB/i.test(writeErrMsg);
    if (!allowSaveAsFallback || isTooLarge) {
      if (writeErr instanceof Error) throw writeErr;
      throw new Error(
        writeErrMsg ||
          '无法写入文件，可能已被移动、只读或访问授权已失效 / Cannot write the file — it may have been moved, be read-only, or access has expired',
      );
    }
    let saved = '';
    try {
      saved = await harmony.saveFile(
        path.split(/[\\/]/).pop() || 'cleardiff.txt',
        b64,
        'application/octet-stream',
      );
    } catch (err) {
      if (isHarmonyCancelError(err)) {
        throw new Error(
          trWeb('保存已取消，原文件未被修改', 'Save cancelled — file was not written'),
        );
      }
      throw err;
    }
    if (!saved || !saved.trim()) {
      throw new Error(
        trWeb('保存已取消，原文件未被修改', 'Save cancelled — file was not written'),
      );
    }
    return saved.trim();
  }
  DEMO_FILES.set(path, bytes);
  DEMO_MTIMES.set(path, Date.now());
  if (allowSaveAsFallback) {
    triggerBrowserBlobDownload(path, bytes, guessMimeFromPath(path));
  }
  return path;
}

export async function copyPathWeb(src: string, dst: string): Promise<number> {
  ensureDemoSeeded();
  const harmony = getHarmonyBridge();
  if (harmony && !src.startsWith('demo://') && !dst.startsWith('demo://')) {
    const ok = await harmony.copyFile(src, dst);
    if (!ok) {
      throw new Error(`复制失败 / Copy failed: ${src} -> ${dst}`);
    }
    return 0;
  }
  const cleanSrc = src.replace(/\/+$/, '');
  const cleanDst = dst.replace(/\/+$/, '');
  if (DEMO_FILES.has(cleanSrc)) {
    const bytes = new Uint8Array(DEMO_FILES.get(cleanSrc)!);
    await writeRawBytesWeb(cleanDst, bytes, false);
    return bytes.length;
  }
  const prefix = `${cleanSrc}/`;
  let total = 0;
  let matched = false;
  for (const [k, v] of Array.from(DEMO_FILES.entries())) {
    if (k.startsWith(prefix)) {
      matched = true;
      const rel = k.slice(prefix.length);
      const copy = new Uint8Array(v);
      await writeRawBytesWeb(`${cleanDst}/${rel}`, copy, false);
      total += copy.length;
    }
  }
  if (matched) return total;
  const raw = await readRawBytesWeb(src);
  await writeRawBytesWeb(dst, raw, false);
  return raw.length;
}

export async function deletePathWeb(target: string): Promise<void> {
  ensureDemoSeeded();
  const harmony = getHarmonyBridge();
  if (harmony && !target.startsWith('demo://')) {
    const ok = await harmony.deletePath(target);
    if (!ok) {
      throw new Error(`删除失败 / Delete failed: ${target}`);
    }
    return;
  }
  const clean = target.replace(/\/+$/, '');
  DEMO_FILES.delete(clean);
  DEMO_MTIMES.delete(clean);
  const prefix = `${clean}/`;
  for (const key of Array.from(DEMO_FILES.keys())) {
    if (key.startsWith(prefix)) {
      DEMO_FILES.delete(key);
      DEMO_MTIMES.delete(key);
    }
  }
}

export async function renamePathWeb(src: string, newName: string): Promise<string> {
  ensureDemoSeeded();
  const cleanName = newName.trim();
  if (!cleanName || cleanName === '.' || cleanName === '..' || /[\\/\0]/.test(cleanName)) {
    throw new Error('名称不能包含路径分隔符或非法字符 / Invalid name');
  }
  const harmony = getHarmonyBridge();
  if (harmony && !src.startsWith('demo://') && typeof harmony.renamePath === 'function') {
    return harmony.renamePath(src, cleanName);
  }
  const cleanSrc = src.replace(/\/+$/, '');
  const slashIdx = cleanSrc.lastIndexOf('/');
  if (slashIdx <= 0) throw new Error('无法重命名根目录 / Cannot rename root');
  const dst = `${cleanSrc.slice(0, slashIdx)}/${cleanName}`;
  if (DEMO_FILES.has(cleanSrc)) {
    const bytes = DEMO_FILES.get(cleanSrc)!;
    const mtime = DEMO_MTIMES.get(cleanSrc) ?? Date.now();
    DEMO_FILES.delete(cleanSrc);
    DEMO_MTIMES.delete(cleanSrc);
    DEMO_FILES.set(dst, bytes);
    DEMO_MTIMES.set(dst, mtime);
    return dst;
  }
  const prefix = `${cleanSrc}/`;
  let moved = false;
  for (const [k, v] of Array.from(DEMO_FILES.entries())) {
    if (k.startsWith(prefix)) {
      moved = true;
      const mtime = DEMO_MTIMES.get(k) ?? Date.now();
      DEMO_FILES.delete(k);
      DEMO_MTIMES.delete(k);
      const nextKey = `${dst}/${k.slice(prefix.length)}`;
      DEMO_FILES.set(nextKey, v);
      DEMO_MTIMES.set(nextKey, mtime);
    }
  }
  if (!moved) throw new Error(`未找到目标路径 / Path not found: ${src}`);
  return dst;
}

export async function createDirPathWeb(parent: string, dirName: string): Promise<string> {
  ensureDemoSeeded();
  const cleanName = dirName.trim();
  if (!cleanName || cleanName === '.' || cleanName === '..' || /[\\/\0]/.test(cleanName)) {
    throw new Error('文件夹名称无效 / Invalid folder name');
  }
  const harmony = getHarmonyBridge();
  if (harmony && !parent.startsWith('demo://') && typeof harmony.createDir === 'function') {
    return harmony.createDir(parent, cleanName);
  }
  const cleanParent = parent.replace(/\/+$/, '');
  const dst = `${cleanParent}/${cleanName}`;
  DEMO_FILES.set(`${dst}/.keep`, new Uint8Array());
  DEMO_MTIMES.set(`${dst}/.keep`, Date.now());
  return dst;
}

export async function touchPathWeb(target: string, timestampMs?: number | null): Promise<void> {
  ensureDemoSeeded();
  const safeMs = typeof timestampMs === 'number' && Number.isFinite(timestampMs) && timestampMs > 0 ? Math.floor(timestampMs) : Date.now();
  const harmony = getHarmonyBridge();
  if (harmony && !target.startsWith('demo://') && typeof harmony.touchPath === 'function') {
    const ok = await harmony.touchPath(target, safeMs);
    if (!ok) {
      throw new Error(`无法更新文件时间戳 / Cannot update the file time: ${target}`);
    }
    return;
  }
  if (DEMO_FILES.has(target)) {
    DEMO_MTIMES.set(target, safeMs);
  }
}

/**
 * Checks the first 8 KB for NUL bytes (excluding UTF-16 LE/BE BOM) or >30% non-printable
 * control bytes (matching Rust `cleardiff-core::is_probably_binary`).
 */
export function isProbablyBinary(bytes: Uint8Array): boolean {
  if (bytes.length === 0) return false;
  // UTF-16 BOM legitimately contains NUL bytes.
  if (
    bytes.length >= 2 &&
    ((bytes[0] === 0xff && bytes[1] === 0xfe) || (bytes[0] === 0xfe && bytes[1] === 0xff))
  ) {
    return false;
  }
  const sampleLen = Math.min(bytes.length, 8192);
  let ctrlCount = 0;
  for (let i = 0; i < sampleLen; i++) {
    const b = bytes[i];
    if (b === 0) return true;
    if (b < 0x09 || (b > 0x0d && b < 0x20 && b !== 0x1b)) {
      ctrlCount++;
    }
  }
  return ctrlCount * 100 > sampleLen * 30;
}

export function decodeTextWithEncoding(
  bytes: Uint8Array,
  encodingOverride?: string | null,
): { text: string; encoding: string; hasBom: boolean; lineEnding: string } {
  let hasBom = false;
  let encoding = 'UTF-8';
  let slice = bytes;

  const trimmedOverride = encodingOverride?.trim() ?? '';
  if (trimmedOverride && trimmedOverride.toLowerCase() !== 'auto') {
    const raw = trimmedOverride;
    const upper = raw.toUpperCase();
    let label = 'utf-8';
    if (upper.includes('GB18030') || upper.includes('GBK') || upper.includes('GB2312')) {
      label = 'gb18030';
      encoding = 'GB18030';
    } else if (upper.includes('UTF-16LE') || upper.includes('UTF-16 LE')) {
      label = 'utf-16le';
      encoding = 'UTF-16 LE';
      if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
        hasBom = true;
        slice = bytes.subarray(2);
      }
    } else if (upper.includes('UTF-16BE') || upper.includes('UTF-16 BE')) {
      label = 'utf-16be';
      encoding = 'UTF-16 BE';
      if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
        hasBom = true;
        slice = bytes.subarray(2);
      }
    } else if (upper.includes('1252') || upper.includes('LATIN')) {
      label = 'windows-1252';
      encoding = 'Windows-1252';
    } else if (upper.includes('BOM')) {
      label = 'utf-8';
      encoding = 'UTF-8 BOM';
      if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
        hasBom = true;
        slice = bytes.subarray(3);
      }
    } else {
      label = raw.toLowerCase();
      encoding = raw;
    }
    let decoded: string;
    try {
      decoded = new TextDecoder(label, { fatal: false }).decode(slice);
    } catch {
      decoded = decUtf8(slice);
      encoding = 'UTF-8';
    }
    const lineEnding = decoded.includes('\r\n') ? 'CRLF' : decoded.includes('\r') ? 'CR' : 'LF';
    return {
      text: decoded.replace(/\r\n/g, '\n').replace(/\r/g, '\n'),
      encoding,
      hasBom,
      lineEnding,
    };
  }

  let decoded: string;
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    hasBom = true;
    encoding = 'UTF-8 BOM';
    slice = bytes.subarray(3);
    decoded = new TextDecoder('utf-8', { fatal: false }).decode(slice);
  } else if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    hasBom = true;
    encoding = 'UTF-16 LE';
    slice = bytes.subarray(2);
    decoded = new TextDecoder('utf-16le', { fatal: false }).decode(slice);
  } else if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    hasBom = true;
    encoding = 'UTF-16 BE';
    slice = bytes.subarray(2);
    decoded = new TextDecoder('utf-16be', { fatal: false }).decode(slice);
  } else {
    // Auto-detect: try strict UTF-8 first; on invalid UTF-8 fall back to GB18030 (covers GBK/GB2312).
    try {
      decoded = new TextDecoder('utf-8', { fatal: true }).decode(slice);
      encoding = 'UTF-8';
    } catch {
      try {
        decoded = new TextDecoder('gb18030', { fatal: false }).decode(slice);
        encoding = 'GB18030';
      } catch {
        decoded = decUtf8(slice);
        encoding = 'UTF-8';
      }
    }
  }
  const lineEnding = decoded.includes('\r\n') ? 'CRLF' : decoded.includes('\r') ? 'CR' : 'LF';
  return {
    text: decoded.replace(/\r\n/g, '\n').replace(/\r/g, '\n'),
    encoding,
    hasBom,
    lineEnding,
  };
}

export async function readTextFileWeb(
  path: string,
  encodingOverride?: string | null,
): Promise<TextFileDocument> {
  if (path.startsWith('git::')) {
    const rest = path.slice('git::'.length);
    const first = rest.indexOf('::');
    const second = first >= 0 ? rest.indexOf('::', first + 2) : -1;
    if (first > 0 && second > first + 2) {
      const repoRoot = rest.slice(0, first);
      const gitRef = rest.slice(first + 2, second);
      const relPath = rest.slice(second + 2);
      return readGitFileContentWeb(repoRoot, gitRef, relPath);
    }
  }
  const demoGitPrefix = 'demo://git/cleardiff-demo/';
  if (path.startsWith(demoGitPrefix)) {
    const relPath = path.slice(demoGitPrefix.length);
    const doc = readGitFileContentWeb('demo://git/cleardiff-demo', 'WORKING_TREE', relPath);
    return { ...doc, path, readOnly: false };
  }
  const st = await assertFullReadableWeb(path);
  const bytes = await readRawBytesWeb(path);
  const fileName = path.split(/[\\/]/).pop() || path;
  const docKind = documentKindFromPath(fileName);
  if (docKind) {
    const extracted = await extractDocumentFromBytes(fileName, bytes);
    if (extracted) {
      const content = extracted.text;
      return {
        path,
        fileName,
        content,
        encoding: 'UTF-8',
        hasBom: false,
        lineEnding: 'LF',
        byteSize: bytes.length,
        lineCount: content === '' ? 0 : content.split('\n').length,
        language: 'plaintext',
        isBinary: false,
        readOnly: true,
        modifiedMs: DEMO_MTIMES.get(path) ?? (st && st.modifiedMs > 0 ? st.modifiedMs : Date.now()),
        sourceFormat: extracted.format,
        extractionNote: trWeb(
          documentExtractionNote(docKind, false),
          documentExtractionNote(docKind, true),
        ),
      };
    }
  }
  const upperOverride = (encodingOverride || '').trim().toUpperCase();
  const explicitUtf16 = upperOverride.includes('UTF-16') || upperOverride.includes('UTF16');
  if (!explicitUtf16 && isProbablyBinary(bytes)) {
    return {
      path,
      fileName,
      content: '',
      encoding: 'Binary',
      hasBom: false,
      lineEnding: 'LF',
      byteSize: bytes.length,
      lineCount: 0,
      language: 'plaintext',
      isBinary: true,
      readOnly: true,
      modifiedMs: DEMO_MTIMES.get(path) ?? (st && st.modifiedMs > 0 ? st.modifiedMs : Date.now()),
    };
  }
  const decoded = decodeTextWithEncoding(bytes, encodingOverride);
  const content = decoded.text;
  const lines = content === '' ? 0 : content.split('\n').length;
  return {
    path,
    fileName,
    content,
    encoding: decoded.encoding,
    hasBom: decoded.hasBom,
    lineEnding: decoded.lineEnding,
    byteSize: bytes.length,
    lineCount: lines,
    language: detectLanguage(path),
    isBinary: false,
    readOnly: false,
    modifiedMs: DEMO_MTIMES.get(path) ?? (st && st.modifiedMs > 0 ? st.modifiedMs : Date.now()),
  };
}

function encodeTextWithEncodingWeb(
  content: string,
  encoding: string,
  lineEnding: string,
  withBom: boolean,
): { bytes: Uint8Array; encoding: string; hasBom: boolean; lineEnding: string; canonicalLf: string } {
  const canonicalLf = content.includes('\r')
    ? content.replace(/\r\n/g, '\n').replace(/\r/g, '\n')
    : content;
  const upperEol = (lineEnding || 'LF').trim().toUpperCase();
  let resolvedEol = 'LF';
  let formatted = canonicalLf;
  if (upperEol === 'CRLF' || upperEol === 'WINDOWS') {
    resolvedEol = 'CRLF';
    formatted = canonicalLf.replace(/\n/g, '\r\n');
  } else if (upperEol === 'CR' || upperEol === 'MAC') {
    resolvedEol = 'CR';
    formatted = canonicalLf.replace(/\n/g, '\r');
  }

  const rawEnc = (encoding || 'UTF-8').trim();
  const upperEnc = rawEnc.toUpperCase();
  if (
    !upperEnc ||
    upperEnc === 'UTF-8' ||
    upperEnc === 'UTF8' ||
    upperEnc === 'UTF-8 BOM' ||
    upperEnc === 'UTF-8-BOM' ||
    upperEnc === 'UTF8-BOM' ||
    upperEnc === 'ASCII' ||
    upperEnc === 'US-ASCII'
  ) {
    const emitBom = Boolean(withBom || upperEnc.includes('BOM'));
    const body = encUtf8(formatted);
    if (emitBom) {
      const out = new Uint8Array(3 + body.length);
      out[0] = 0xef;
      out[1] = 0xbb;
      out[2] = 0xbf;
      out.set(body, 3);
      return { bytes: out, encoding: 'UTF-8 BOM', hasBom: true, lineEnding: resolvedEol, canonicalLf };
    }
    return { bytes: body, encoding: 'UTF-8', hasBom: false, lineEnding: resolvedEol, canonicalLf };
  }

  if (
    upperEnc === 'UTF-16 LE' ||
    upperEnc === 'UTF-16LE' ||
    upperEnc === 'UTF16LE' ||
    upperEnc === 'UTF16-LE'
  ) {
    const out = new Uint8Array(2 + formatted.length * 2);
    out[0] = 0xff;
    out[1] = 0xfe;
    for (let i = 0; i < formatted.length; i++) {
      const code = formatted.charCodeAt(i);
      out[2 + i * 2] = code & 0xff;
      out[2 + i * 2 + 1] = (code >> 8) & 0xff;
    }
    return { bytes: out, encoding: 'UTF-16 LE', hasBom: true, lineEnding: resolvedEol, canonicalLf };
  }

  if (
    upperEnc === 'UTF-16 BE' ||
    upperEnc === 'UTF-16BE' ||
    upperEnc === 'UTF16BE' ||
    upperEnc === 'UTF16-BE'
  ) {
    const out = new Uint8Array(2 + formatted.length * 2);
    out[0] = 0xfe;
    out[1] = 0xff;
    for (let i = 0; i < formatted.length; i++) {
      const code = formatted.charCodeAt(i);
      out[2 + i * 2] = (code >> 8) & 0xff;
      out[2 + i * 2 + 1] = code & 0xff;
    }
    return { bytes: out, encoding: 'UTF-16 BE', hasBom: true, lineEnding: resolvedEol, canonicalLf };
  }

  throw new Error(
    `当前离线环境不支持以 ${rawEnc} 编码保存，请先将编码切换为 UTF-8（或 UTF-16）后再保存 / Saving in ${rawEnc} encoding is not supported in this runtime; please switch the encoding to UTF-8 (or UTF-16) before saving`,
  );
}

export async function saveTextFileWeb(
  path: string,
  content: string,
  encoding: string,
  lineEnding: string,
  withBom: boolean,
): Promise<TextFileStats> {
  if (documentKindFromPath(path)) {
    throw new Error(
      trWeb(
        '不能把提取出的纯文本覆盖回 Word / PDF / 演示文稿原文件，请另存为 .txt 或 .md',
        'Cannot overwrite the original document with extracted plain text; save as .txt or .md',
      ),
    );
  }
  if (path.startsWith('git::') || path.includes('!/')) {
    throw new Error(
      trWeb(
        '无法直接覆盖只读虚拟路径（Git 历史版本或压缩包条目）',
        'Cannot overwrite a read-only item (Git history version or archive entry)',
      ),
    );
  }
  const encoded = encodeTextWithEncodingWeb(content, encoding, lineEnding, withBom);
  const demoGitPrefix = 'demo://git/cleardiff-demo/';
  let savedPath = path;
  if (path.startsWith(demoGitPrefix)) {
    const relPath = path.slice(demoGitPrefix.length);
    DEMO_GIT_WORKING_TREE[relPath] = encoded.canonicalLf;
  } else {
    savedPath = await writeRawBytesWeb(path, encoded.bytes);
  }
  return {
    path: savedPath,
    byteSize: encoded.bytes.length,
    lineCount: encoded.canonicalLf === '' ? 0 : encoded.canonicalLf.split('\n').length,
    encoding: encoded.encoding,
    hasBom: encoded.hasBom,
    lineEnding: encoded.lineEnding,
  };
}

// ---------- Text Diff Engine (Linear-Space Myers O(ND) + Patience + Inline Diff) ----------

function normalizeLine(line: string, opts: TextDiffOptions, regexes: RegExp[]): string {
  let s = opts.ignoreLineEndings ? line.replace(/\r$/, '') : line;
  if (opts.ignoreComments) {
    const t = s.trimStart();
    if (t.startsWith('//') || t.startsWith('#') || t.startsWith('--')) return '';
    s = s.replace(/\/\*[\s\S]*?\*\//g, '');
  }
  for (const re of regexes) s = s.replace(re, '');
  if (opts.ignoreNumbers) s = s.replace(/\d+(?:\.\d+)?/g, '');
  if (opts.ignoreBlankLines && s.trim() === '') return '';
  if (opts.whitespace === 'ignoreLeading') s = s.trimStart();
  else if (opts.whitespace === 'ignoreTrailing') s = s.trimEnd();
  else if (opts.whitespace === 'ignoreChanges') s = s.replace(/\s+/g, ' ').trim();
  else if (opts.whitespace === 'ignoreAll') s = s.replace(/\s+/g, '');
  if (opts.ignoreCase) s = s.toLowerCase();
  return s;
}

interface DiffOp {
  type: 'equal' | 'delete' | 'insert' | 'replace';
  a0: number;
  a1: number;
  b0: number;
  b1: number;
}

const MAX_MYERS_D = 4096;
const MAX_MYERS_STEP_BUDGET = 12_000_000;

/** Finds Patience unique-line anchors over integer-interned token arrays in O((N+M) + U log U). */
function findPatienceAnchorsInt(
  a: Int32Array,
  b: Int32Array,
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  vocabSize: number,
): Array<[number, number]> {
  const aPos = new Int32Array(vocabSize).fill(-2);
  for (let i = a0; i < a1; i++) {
    const id = a[i];
    aPos[id] = aPos[id] === -2 ? i : -1;
  }
  const bPos = new Int32Array(vocabSize).fill(-2);
  for (let j = b0; j < b1; j++) {
    const id = b[j];
    if (aPos[id] < 0) continue;
    bPos[id] = bPos[id] === -2 ? j : -1;
  }

  const pairs: Array<[number, number]> = [];
  for (let i = a0; i < a1; i++) {
    const id = a[i];
    if (aPos[id] !== i) continue;
    const j = bPos[id];
    if (j >= 0) {
      pairs.push([i, j]);
    }
  }
  if (pairs.length === 0) return pairs;

  // O(U log U) Longest Increasing Subsequence on b-indices
  const tails: number[] = [];
  const prev = new Int32Array(pairs.length).fill(-1);
  for (let i = 0; i < pairs.length; i++) {
    const bj = pairs[i][1];
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (pairs[tails[mid]][1] < bj) lo = mid + 1;
      else hi = mid;
    }
    if (lo > 0) prev[i] = tails[lo - 1];
    tails[lo] = i;
  }

  const lis: Array<[number, number]> = [];
  let cur = tails[tails.length - 1];
  while (cur >= 0) {
    lis.push(pairs[cur]);
    cur = prev[cur];
  }
  lis.reverse();
  return lis;
}

interface MyersMiddleSplit {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

function findMyersMiddleSnakeInt(
  a: Int32Array,
  b: Int32Array,
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  vf: Int32Array,
  vb: Int32Array,
  vOffset: number,
  budget: { remaining: number },
): MyersMiddleSplit | null {
  const N = a1 - a0;
  const M = b1 - b0;
  const maxD = Math.ceil((N + M) / 2);
  const dLimit = Math.min(maxD, vOffset - 1);
  const delta = N - M;
  const front = (delta & 1) !== 0;

  vf[vOffset + 1] = 0;
  vb[vOffset + 1] = 0;

  let dReached = 0;
  let result: MyersMiddleSplit | null = null;

  for (let d = 0; d <= dLimit; d++) {
    dReached = d;
    if (budget.remaining <= 0) break;

    // Forward pass (k1 = x1 - y1, clamped to [-M, N])
    let k1Lo = -d;
    if (k1Lo < -M) k1Lo = -M + (((-M ^ d) & 1) !== 0 ? 1 : 0);
    const k1Hi = Math.min(d, N);

    for (let k1 = k1Lo; k1 <= k1Hi; k1 += 2) {
      budget.remaining--;
      const leftVal = k1 > -d ? vf[vOffset + k1 - 1] : -1;
      const rightVal = k1 < d || d === 0 ? vf[vOffset + k1 + 1] : -1;
      if (leftVal === -1 && rightVal === -1) {
        vf[vOffset + k1] = -1;
        continue;
      }
      let x1: number;
      if (leftVal === -1 || (rightVal !== -1 && leftVal < rightVal)) {
        x1 = rightVal;
      } else {
        x1 = leftVal + 1;
      }
      let y1 = x1 - k1;
      if (x1 > N || y1 > M || x1 < 0 || y1 < 0) {
        vf[vOffset + k1] = -1;
        continue;
      }
      const xStart = x1;
      const yStart = y1;
      while (x1 < N && y1 < M && a[a0 + x1] === b[b0 + y1]) {
        x1++;
        y1++;
      }
      vf[vOffset + k1] = x1;

      if (front) {
        const k2 = delta - k1;
        if (k2 >= -(d - 1) && k2 <= d - 1) {
          const x2 = vb[vOffset + k2];
          if (x2 !== -1 && x1 >= N - x2) {
            result = { x0: xStart, y0: yStart, x1, y1 };
            break;
          }
        }
      }
    }
    if (result) break;

    // Backward pass (k2 = x2 - y2 where x2 = N - x, y2 = M - y)
    let k2Lo = -d;
    if (k2Lo < -M) k2Lo = -M + (((-M ^ d) & 1) !== 0 ? 1 : 0);
    const k2Hi = Math.min(d, N);

    for (let k2 = k2Lo; k2 <= k2Hi; k2 += 2) {
      budget.remaining--;
      const leftVal = k2 > -d ? vb[vOffset + k2 - 1] : -1;
      const rightVal = k2 < d || d === 0 ? vb[vOffset + k2 + 1] : -1;
      if (leftVal === -1 && rightVal === -1) {
        vb[vOffset + k2] = -1;
        continue;
      }
      let x2: number;
      if (leftVal === -1 || (rightVal !== -1 && leftVal < rightVal)) {
        x2 = rightVal;
      } else {
        x2 = leftVal + 1;
      }
      let y2 = x2 - k2;
      if (x2 > N || y2 > M || x2 < 0 || y2 < 0) {
        vb[vOffset + k2] = -1;
        continue;
      }
      const x2Start = x2;
      const y2Start = y2;
      while (x2 < N && y2 < M && a[a1 - 1 - x2] === b[b1 - 1 - y2]) {
        x2++;
        y2++;
      }
      vb[vOffset + k2] = x2;

      if (!front) {
        const k1 = delta - k2;
        if (k1 >= -d && k1 <= d) {
          const x1 = vf[vOffset + k1];
          if (x1 !== -1 && x1 >= N - x2) {
            result = {
              x0: N - x2,
              y0: M - y2,
              x1: N - x2Start,
              y1: M - y2Start,
            };
            break;
          }
        }
      }
    }
    if (result) break;
  }

  // Clean only the touched diagonal range back to -1 in O(dReached).
  const resetStart = Math.max(0, vOffset - dReached - 1);
  const resetEnd = Math.min(vf.length, vOffset + dReached + 2);
  vf.fill(-1, resetStart, resetEnd);
  vb.fill(-1, resetStart, resetEnd);
  return result;
}

function pushCoalescedOp(ops: DiffOp[], next: DiffOp): void {
  if (next.a0 === next.a1 && next.b0 === next.b1) return;
  const prev = ops[ops.length - 1];
  if (!prev) {
    ops.push(next);
    return;
  }
  if (prev.type === 'equal' && next.type === 'equal' && prev.a1 === next.a0 && prev.b1 === next.b0) {
    prev.a1 = next.a1;
    prev.b1 = next.b1;
    return;
  }
  if (prev.type !== 'equal' && next.type !== 'equal' && prev.a1 === next.a0 && prev.b1 === next.b0) {
    prev.a1 = next.a1;
    prev.b1 = next.b1;
    const hasA = prev.a1 > prev.a0;
    const hasB = prev.b1 > prev.b0;
    prev.type = hasA && hasB ? 'replace' : hasA ? 'delete' : 'insert';
    return;
  }
  ops.push(next);
}

/**
 * Exact O((N+M)D) linear-space Myers divide-and-conquer diff with optional Patience
 * unique-line anchoring. Trims common prefix/suffix upfront and interns the middle
 * slices into dense Int32Array token IDs for ~2-3x faster V8/ArkTS comparisons.
 */
function lcsDiffOps(
  a: string[],
  b: string[],
  algorithm: 'myers' | 'patience' = 'myers',
): { ops: DiffOp[]; approximate: boolean } {
  const ops: DiffOp[] = [];
  let approximate = false;
  const lenA = a.length;
  const lenB = b.length;
  if (lenA === 0 && lenB === 0) return { ops, approximate };

  // Fast O(min(N,M)) outer prefix & suffix trim before interning
  let pre = 0;
  const minLen = Math.min(lenA, lenB);
  while (pre < minLen && a[pre] === b[pre]) pre++;
  let endA = lenA;
  let endB = lenB;
  while (endA > pre && endB > pre && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  if (pre > 0) {
    ops.push({ type: 'equal', a0: 0, a1: pre, b0: 0, b1: pre });
  }
  const midLenA = endA - pre;
  const midLenB = endB - pre;
  if (midLenA === 0 && midLenB === 0) {
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }
  if (midLenA === 0) {
    ops.push({ type: 'insert', a0: pre, a1: pre, b0: pre, b1: endB });
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }
  if (midLenB === 0) {
    ops.push({ type: 'delete', a0: pre, a1: endA, b0: pre, b1: pre });
    if (endA < lenA) ops.push({ type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
    return { ops, approximate };
  }

  // Intern the remaining differing middle slices into compact Int32Arrays
  const vocab = new Map<string, number>();
  let nextId = 0;
  const aIds = new Int32Array(midLenA);
  for (let i = 0; i < midLenA; i++) {
    const s = a[pre + i];
    let id = vocab.get(s);
    if (id === undefined) {
      id = nextId++;
      vocab.set(s, id);
    }
    aIds[i] = id;
  }
  const bIds = new Int32Array(midLenB);
  for (let j = 0; j < midLenB; j++) {
    const s = b[pre + j];
    let id = vocab.get(s);
    if (id === undefined) {
      id = nextId++;
      vocab.set(s, id);
    }
    bIds[j] = id;
  }

  const maxCap = Math.min(Math.ceil((midLenA + midLenB) / 2), MAX_MYERS_D);
  const vOffset = maxCap + 1;
  const vf = new Int32Array(vOffset * 2 + 1).fill(-1);
  const vb = new Int32Array(vOffset * 2 + 1).fill(-1);
  const budget = { remaining: MAX_MYERS_STEP_BUDGET };

  // Explicit iterative task stack avoids call-stack overflow on deep diffs.
  type DiffTask =
    | { kind: 'emit'; op: DiffOp }
    | { kind: 'diff'; a0: number; a1: number; b0: number; b1: number; tryPatience: boolean };

  const stack: DiffTask[] = [
    { kind: 'diff', a0: 0, a1: midLenA, b0: 0, b1: midLenB, tryPatience: algorithm === 'patience' },
  ];

  const emitShifted = (op: DiffOp) => {
    pushCoalescedOp(ops, {
      type: op.type,
      a0: op.a0 + pre,
      a1: op.a1 + pre,
      b0: op.b0 + pre,
      b1: op.b1 + pre,
    });
  };

  while (stack.length > 0) {
    const task = stack.pop()!;
    if (task.kind === 'emit') {
      emitShifted(task.op);
      continue;
    }

    let { a0, a1, b0, b1 } = task;
    // Trim common prefix (integer comparisons)
    const origA0 = a0;
    const origB0 = b0;
    while (a0 < a1 && b0 < b1 && aIds[a0] === bIds[b0]) {
      a0++;
      b0++;
    }
    if (a0 > origA0) {
      emitShifted({ type: 'equal', a0: origA0, a1: a0, b0: origB0, b1: b0 });
    }

    // Trim common suffix (integer comparisons)
    const origA1 = a1;
    const origB1 = b1;
    while (a1 > a0 && b1 > b0 && aIds[a1 - 1] === bIds[b1 - 1]) {
      a1--;
      b1--;
    }
    if (origA1 > a1) {
      stack.push({
        kind: 'emit',
        op: { type: 'equal', a0: a1, a1: origA1, b0: b1, b1: origB1 },
      });
    }

    const n = a1 - a0;
    const m = b1 - b0;
    if (n === 0 && m === 0) continue;
    if (n === 0) {
      emitShifted({ type: 'insert', a0, a1: a0, b0, b1 });
      continue;
    }
    if (m === 0) {
      emitShifted({ type: 'delete', a0, a1, b0, b1: b0 });
      continue;
    }

    // Optional Patience pass: split large regions at unique-line LIS anchors first.
    if (task.tryPatience && n + m >= 8) {
      const anchors = findPatienceAnchorsInt(aIds, bIds, a0, a1, b0, b1, nextId);
      if (anchors.length > 0) {
        let prevA = a1;
        let prevB = b1;
        for (let idx = anchors.length - 1; idx >= 0; idx--) {
          const [ai, bi] = anchors[idx];
          if (ai + 1 < prevA || bi + 1 < prevB) {
            stack.push({
              kind: 'diff',
              a0: ai + 1,
              a1: prevA,
              b0: bi + 1,
              b1: prevB,
              tryPatience: true,
            });
          }
          stack.push({
            kind: 'emit',
            op: { type: 'equal', a0: ai, a1: ai + 1, b0: bi, b1: bi + 1 },
          });
          prevA = ai;
          prevB = bi;
        }
        if (a0 < prevA || b0 < prevB) {
          stack.push({
            kind: 'diff',
            a0,
            a1: prevA,
            b0,
            b1: prevB,
            tryPatience: true,
          });
        }
        continue;
      }
    }

    const split = findMyersMiddleSnakeInt(aIds, bIds, a0, a1, b0, b1, vf, vb, vOffset, budget);
    if (!split) {
      const fallbackAnchors = findPatienceAnchorsInt(aIds, bIds, a0, a1, b0, b1, nextId);
      if (fallbackAnchors.length > 0) {
        let prevA = a1;
        let prevB = b1;
        for (let idx = fallbackAnchors.length - 1; idx >= 0; idx--) {
          const [ai, bi] = fallbackAnchors[idx];
          if (ai + 1 < prevA || bi + 1 < prevB) {
            stack.push({
              kind: 'diff',
              a0: ai + 1,
              a1: prevA,
              b0: bi + 1,
              b1: prevB,
              tryPatience: false,
            });
          }
          stack.push({
            kind: 'emit',
            op: { type: 'equal', a0: ai, a1: ai + 1, b0: bi, b1: bi + 1 },
          });
          prevA = ai;
          prevB = bi;
        }
        if (a0 < prevA || b0 < prevB) {
          stack.push({
            kind: 'diff',
            a0,
            a1: prevA,
            b0,
            b1: prevB,
            tryPatience: false,
          });
        }
        continue;
      }
      approximate = true;
      emitShifted({ type: 'replace', a0, a1, b0, b1 });
      continue;
    }

    const midA0 = a0 + split.x0;
    const midB0 = b0 + split.y0;
    const midA1 = a0 + split.x1;
    const midB1 = b0 + split.y1;

    const leftShrank = (midA0 - a0) + (midB0 - b0) < n + m;
    const rightShrank = (a1 - midA1) + (b1 - midB1) < n + m;
    if (!leftShrank || !rightShrank) {
      approximate = true;
      emitShifted({ type: 'replace', a0, a1, b0, b1 });
      continue;
    }

    if (midA1 < a1 || midB1 < b1) {
      stack.push({
        kind: 'diff',
        a0: midA1,
        a1,
        b0: midB1,
        b1,
        tryPatience: false,
      });
    }
    if (midA1 > midA0) {
      stack.push({
        kind: 'emit',
        op: { type: 'equal', a0: midA0, a1: midA1, b0: midB0, b1: midB1 },
      });
    }
    if (midA0 > a0 || midB0 > b0) {
      stack.push({
        kind: 'diff',
        a0,
        a1: midA0,
        b0,
        b1: midB0,
        tryPatience: false,
      });
    }
  }

  if (endA < lenA) {
    pushCoalescedOp(ops, { type: 'equal', a0: endA, a1: lenA, b0: endB, b1: lenB });
  }

  return { ops, approximate };
}

function tokenizeInlineWords(text: string): string[] {
  return text.match(/[A-Za-z0-9_\u4e00-\u9fff]+|\s+|[^\sA-Za-z0-9_\u4e00-\u9fff]/g) ?? [];
}

function computeInlineWeb(
  left: string,
  right: string,
  wordLevel = false,
): [InlineSpan[], InlineSpan[]] {
  if (left.length > 1000 || right.length > 1000) {
    return [[{ text: left, changed: true }], [{ text: right, changed: true }]];
  }
  const a = wordLevel ? tokenizeInlineWords(left) : Array.from(left);
  const b = wordLevel ? tokenizeInlineWords(right) : Array.from(right);
  const { ops } = lcsDiffOps(a, b);
  const ls: InlineSpan[] = [];
  const rs: InlineSpan[] = [];
  const push = (arr: InlineSpan[], text: string, changed: boolean) => {
    if (!text) return;
    const last = arr[arr.length - 1];
    if (last && last.changed === changed) last.text += text;
    else arr.push({ text, changed });
  };
  for (const op of ops) {
    if (op.type === 'equal') {
      const seg = a.slice(op.a0, op.a1).join('');
      push(ls, seg, false);
      push(rs, seg, false);
    } else {
      if (op.a1 > op.a0) push(ls, a.slice(op.a0, op.a1).join(''), true);
      if (op.b1 > op.b0) push(rs, b.slice(op.b0, op.b1).join(''), true);
    }
  }
  return [ls, rs];
}

export function diffTextsWeb(left: string, right: string, opts: TextDiffOptions): TextDiffResult {
  const leftRaw = left === '' ? [] : left.split('\n');
  const rightRaw = right === '' ? [] : right.split('\n');
  const regexes: RegExp[] = [];
  for (const p of opts.unimportantRegexes || []) {
    const re = compileSafeRegex(p, 'g');
    if (re) regexes.push(re);
  }
  const fastExact =
    !opts.ignoreCase &&
    !opts.ignoreComments &&
    !opts.ignoreNumbers &&
    !opts.ignoreBlankLines &&
    opts.whitespace === 'exact' &&
    regexes.length === 0;
  const stripCr = (s: string) => (s.length > 0 && s.charCodeAt(s.length - 1) === 13 ? s.slice(0, -1) : s);
  const lk = fastExact
    ? (opts.ignoreLineEndings ? leftRaw.map(stripCr) : leftRaw)
    : leftRaw.map((l) => normalizeLine(l, opts, regexes));
  const rk = fastExact
    ? (opts.ignoreLineEndings ? rightRaw.map(stripCr) : rightRaw)
    : rightRaw.map((r) => normalizeLine(r, opts, regexes));
  const { ops, approximate } = lcsDiffOps(lk, rk, opts.algorithm === 'patience' ? 'patience' : 'myers');

  const rows: AlignedDiffRow[] = [];
  const hunks: DiffHunkSummary[] = [];
  const stats = {
    totalRows: 0,
    sameLines: 0,
    unimportantLines: 0,
    changedLines: 0,
    leftOnlyLines: 0,
    rightOnlyLines: 0,
    totalHunks: 0,
  };

  for (const op of ops) {
    if (op.type === 'equal') {
      for (let k = 0; k < op.a1 - op.a0; k++) {
        const li = op.a0 + k;
        const ri = op.b0 + k;
        const lt = leftRaw[li].replace(/\r$/, '');
        const rt = rightRaw[ri].replace(/\r$/, '');
        const kind: DiffRowKind = lt === rt ? 'equal' : 'unimportant';
        if (kind === 'equal') stats.sameLines++;
        else stats.unimportantLines++;
        rows.push({
          rowIndex: rows.length,
          kind,
          hunkId: null,
          leftLineNo: li + 1,
          rightLineNo: ri + 1,
          leftText: lt,
          rightText: rt,
          leftSpans: null,
          rightSpans: null,
        });
      }
    } else {
      let lStart = op.a0;
      let lEnd = op.a1;
      let rStart = op.b0;
      let rEnd = op.b1;

      if (opts.ignoreBlankLines) {
        while (lStart < lEnd && leftRaw[lStart].trim() === '') {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: lStart + 1,
            rightLineNo: null,
            leftText: leftRaw[lStart].replace(/\r$/, ''),
            rightText: null,
            leftSpans: null,
            rightSpans: null,
          });
          lStart++;
        }
        while (rStart < rEnd && rightRaw[rStart].trim() === '') {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: null,
            rightLineNo: rStart + 1,
            leftText: null,
            rightText: rightRaw[rStart].replace(/\r$/, ''),
            leftSpans: null,
            rightSpans: null,
          });
          rStart++;
        }
        while (lEnd > lStart && leftRaw[lEnd - 1].trim() === '') {
          lEnd--;
        }
        while (rEnd > rStart && rightRaw[rEnd - 1].trim() === '') {
          rEnd--;
        }
      }

      const lenA = lEnd - lStart;
      const lenB = rEnd - rStart;
      const pair = Math.max(lenA, lenB);

      if (pair > 0) {
        const hunkId = hunks.length;
        const hunkKind: DiffRowKind =
          lenA > 0 && lenB > 0 ? 'changed' : lenA > 0 ? 'leftOnly' : 'rightOnly';
        hunks.push({
          id: hunkId,
          startRow: rows.length,
          endRow: rows.length + pair - 1,
          leftStartLine: lStart + 1,
          leftLineCount: lenA,
          rightStartLine: rStart + 1,
          rightLineCount: lenB,
          kind: hunkKind,
        });
        for (let k = 0; k < pair; k++) {
          const hasL = k < lenA;
          const hasR = k < lenB;
          if (hasL && hasR) {
            const lt = leftRaw[lStart + k].replace(/\r$/, '');
            const rt = rightRaw[rStart + k].replace(/\r$/, '');
            const [ls, rs] = opts.computeInline
              ? computeInlineWeb(lt, rt, Boolean(opts.wordLevelInline))
              : [null, null];
            stats.changedLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'changed',
              hunkId,
              leftLineNo: lStart + k + 1,
              rightLineNo: rStart + k + 1,
              leftText: lt,
              rightText: rt,
              leftSpans: ls,
              rightSpans: rs,
            });
          } else if (hasL) {
            stats.leftOnlyLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'leftOnly',
              hunkId,
              leftLineNo: lStart + k + 1,
              rightLineNo: null,
              leftText: leftRaw[lStart + k].replace(/\r$/, ''),
              rightText: null,
              leftSpans: null,
              rightSpans: null,
            });
          } else {
            stats.rightOnlyLines++;
            rows.push({
              rowIndex: rows.length,
              kind: 'rightOnly',
              hunkId,
              leftLineNo: null,
              rightLineNo: rStart + k + 1,
              leftText: null,
              rightText: rightRaw[rStart + k].replace(/\r$/, ''),
              leftSpans: null,
              rightSpans: null,
            });
          }
        }
      }

      if (opts.ignoreBlankLines) {
        for (let li = lEnd; li < op.a1; li++) {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: li + 1,
            rightLineNo: null,
            leftText: leftRaw[li].replace(/\r$/, ''),
            rightText: null,
            leftSpans: null,
            rightSpans: null,
          });
        }
        for (let ri = rEnd; ri < op.b1; ri++) {
          stats.unimportantLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'unimportant',
            hunkId: null,
            leftLineNo: null,
            rightLineNo: ri + 1,
            leftText: null,
            rightText: rightRaw[ri].replace(/\r$/, ''),
            leftSpans: null,
            rightSpans: null,
          });
        }
      }
    }
  }
  stats.totalRows = rows.length;
  stats.totalHunks = hunks.length;
  const result: TextDiffResult = approximate ? { rows, hunks, stats, approximate: true } : { rows, hunks, stats };
  if (opts.detectMoved) {
    return annotateMovedBlocks(result, opts);
  }
  return result;
}

// ---------- 3-Way Merge Engine ----------

export function mergeThreeWayWeb(left: string, base: string, right: string): ThreeWayMergeResult {
  const ll = left === '' ? [] : left.replace(/\r\n/g, '\n').split('\n');
  const bl = base === '' ? [] : base.replace(/\r\n/g, '\n').split('\n');
  const rl = right === '' ? [] : right.replace(/\r\n/g, '\n').split('\n');

  const lOps = lcsDiffOps(bl, ll).ops.filter((o) => o.type !== 'equal');
  const rOps = lcsDiffOps(bl, rl).ops.filter((o) => o.type !== 'equal');

  const hunks: MergeHunk[] = [];
  let conflictCount = 0;
  let autoMergedCount = 0;
  let li = 0;
  let ri = 0;
  let bPos = 0;
  let lPos = 0;
  let rPos = 0;

  while (li < lOps.length || ri < rOps.length) {
    const nl = li < lOps.length ? lOps[li].a0 : Number.MAX_SAFE_INTEGER;
    const nr = ri < rOps.length ? rOps[ri].a0 : Number.MAX_SAFE_INTEGER;
    const start = Math.min(nl, nr);

    if (start > bPos) {
      const cnt = start - bPos;
      const seg = bl.slice(bPos, start);
      hunks.push({
        id: hunks.length,
        kind: 'equal',
        resolution: 'autoMerged',
        baseStart: bPos + 1,
        leftStart: lPos + 1,
        rightStart: rPos + 1,
        baseLines: seg,
        leftLines: ll.slice(lPos, lPos + cnt),
        rightLines: rl.slice(rPos, rPos + cnt),
        mergedLines: seg,
      });
      bPos = start;
      lPos += cnt;
      rPos += cnt;
    }

    let bEnd = start;
    let hasL = false;
    let hasR = false;
    let lEnd = lPos;
    let rEnd = rPos;
    if (nl === start) bEnd = Math.max(bEnd, lOps[li].a1);
    if (nr === start) bEnd = Math.max(bEnd, rOps[ri].a1);

    let extended = true;
    while (extended) {
      extended = false;
      while (li < lOps.length && (lOps[li].a0 < bEnd || (lOps[li].a0 === bEnd && lOps[li].a0 === start))) {
        hasL = true;
        if (lOps[li].a1 > bEnd) {
          bEnd = lOps[li].a1;
          extended = true;
        }
        lEnd = lOps[li].b1;
        li++;
      }
      while (ri < rOps.length && (rOps[ri].a0 < bEnd || (rOps[ri].a0 === bEnd && rOps[ri].a0 === start))) {
        hasR = true;
        if (rOps[ri].a1 > bEnd) {
          bEnd = rOps[ri].a1;
          extended = true;
        }
        rEnd = rOps[ri].b1;
        ri++;
      }
    }

    const delta = bEnd - bPos;
    if (!hasL) lEnd = lPos + delta;
    else if (li > 0 && bEnd > lOps[li - 1].a1) lEnd = lOps[li - 1].b1 + (bEnd - lOps[li - 1].a1);
    if (!hasR) rEnd = rPos + delta;
    else if (ri > 0 && bEnd > rOps[ri - 1].a1) rEnd = rOps[ri - 1].b1 + (bEnd - rOps[ri - 1].a1);

    const bSeg = bl.slice(bPos, bEnd);
    const lSeg = ll.slice(lPos, lEnd);
    const rSeg = rl.slice(rPos, rEnd);

    if (hasL && !hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'leftChanged', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
      });
    } else if (!hasL && hasR) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'rightChanged', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: rSeg,
      });
    } else if (lSeg.join('\n') === rSeg.join('\n')) {
      autoMergedCount++;
      hunks.push({
        id: hunks.length, kind: 'bothSame', resolution: 'autoMerged',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg, mergedLines: lSeg,
      });
    } else {
      conflictCount++;
      hunks.push({
        id: hunks.length, kind: 'conflict', resolution: 'unresolved',
        baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
        baseLines: bSeg, leftLines: lSeg, rightLines: rSeg,
        mergedLines: ['<<<<<<< LEFT', ...lSeg, '=======', ...rSeg, '>>>>>>> RIGHT'],
      });
    }

    bPos = bEnd;
    lPos = lEnd;
    rPos = rEnd;
  }

  if (bPos < bl.length) {
    const seg = bl.slice(bPos);
    hunks.push({
      id: hunks.length, kind: 'equal', resolution: 'autoMerged',
      baseStart: bPos + 1, leftStart: lPos + 1, rightStart: rPos + 1,
      baseLines: seg, leftLines: ll.slice(lPos), rightLines: rl.slice(rPos), mergedLines: seg,
    });
  }

  return {
    hunks,
    mergedText: hunks.flatMap((h) => h.mergedLines).join('\n'),
    conflictCount,
    autoMergedCount,
  };
}

// ---------- Folder Compare & Sync (Demo + HarmonyOS FS) ----------

interface WebFsItem {
  relPath: string;
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
  isArchiveEntry?: boolean;
  crc32?: number | null;
}

function raceAbortWeb<T>(p: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return p;
  if (signal.aborted) return Promise.reject(createAbortError());
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(createAbortError());
    signal.addEventListener('abort', onAbort, { once: true });
    p.then(
      (v) => {
        signal.removeEventListener('abort', onAbort);
        resolve(v);
      },
      (e) => {
        signal.removeEventListener('abort', onAbort);
        reject(e);
      },
    );
  });
}

interface WebFolderScanResult {
  entries: Map<string, WebFsItem>;
  truncated: boolean;
}

async function scanFolderWeb(root: string, signal?: AbortSignal): Promise<WebFolderScanResult> {
  ensureDemoSeeded();
  if (signal?.aborted) throw createAbortError();
  const map = new Map<string, WebFsItem>();
  let truncated = false;
  if (isZipArchivePath(root)) {
    const zip = await raceAbortWeb(loadZipIndexWeb(root), signal);
    let n = 0;
    for (const entry of zip.entries) {
      if ((++n & 2047) === 0 && signal?.aborted) throw createAbortError();
      const parts = entry.relPath.split('/');
      for (let i = 1; i < parts.length; i++) {
        const dirRel = parts.slice(0, i).join('/');
        if (!map.has(dirRel)) {
          map.set(dirRel, {
            relPath: dirRel,
            fullPath: `${root}!/${dirRel}`,
            size: 0,
            modifiedMs: entry.modifiedMs,
            isDir: true,
            isArchiveEntry: true,
            crc32: null,
          });
        }
      }
      map.set(entry.relPath, {
        relPath: entry.relPath,
        fullPath: `${root}!/${entry.relPath}`,
        size: entry.size,
        modifiedMs: entry.modifiedMs,
        isDir: entry.isDir,
        isArchiveEntry: true,
        crc32: entry.isDir ? null : entry.crc32,
      });
    }
    return { entries: map, truncated };
  }
  if (root.startsWith('demo://')) {
    const prefix = root.endsWith('/') ? root : `${root}/`;
    for (const [fullPath, bytes] of DEMO_FILES.entries()) {
      if (!fullPath.startsWith(prefix)) continue;
      const rel = fullPath.slice(prefix.length);
      const parts = rel.split('/');
      for (let i = 1; i < parts.length; i++) {
        const dirRel = parts.slice(0, i).join('/');
        if (!map.has(dirRel)) {
          map.set(dirRel, {
            relPath: dirRel,
            fullPath: `${prefix}${dirRel}`,
            size: 0,
            modifiedMs: 0,
            isDir: true,
          });
        }
      }
      map.set(rel, {
        relPath: rel,
        fullPath,
        size: bytes.length,
        modifiedMs: DEMO_MTIMES.get(fullPath) ?? Date.now(),
        isDir: false,
      });
    }
    return { entries: map, truncated };
  }

  const harmony = getHarmonyBridge();
  if (harmony) {
    // The native listing walks the whole tree in one call; race it against the abort signal
    const raw = await raceAbortWeb(harmony.listDirectoryJson(root), signal);
    if (signal?.aborted) throw createAbortError();
    const parsed = JSON.parse(raw || '[]') as
      | WebFsItem[]
      | { entries?: WebFsItem[]; truncated?: boolean };
    let list: WebFsItem[];
    if (Array.isArray(parsed)) {
      list = parsed;
    } else if (parsed && typeof parsed === 'object' && Array.isArray(parsed.entries)) {
      list = parsed.entries;
      if (parsed.truncated) truncated = true;
    } else {
      list = [];
    }
    for (const item of list) {
      map.set(item.relPath, item);
    }
  }
  return { entries: map, truncated };
}

interface CompiledMask {
  hasSlash: boolean;
  pattern: string;
}

function compileMaskList(masks: string[]): CompiledMask[] {
  const out: CompiledMask[] = [];
  for (const raw of masks) {
    const m = raw.trim().replace(/\\/g, '/');
    if (!m) continue;
    out.push({ hasSlash: m.includes('/'), pattern: m });
  }
  return out;
}

function matchesCompiledMasks(relPath: string, name: string, masks: CompiledMask[]): boolean {
  let segs: string[] | null = null;
  for (const cm of masks) {
    if (cm.hasSlash) {
      if (matchGlobLinear(cm.pattern, relPath)) return true;
    } else {
      if (matchGlobLinear(cm.pattern, name)) return true;
      if (!segs) segs = relPath.split('/');
      if (segs.some((s) => matchGlobLinear(cm.pattern, s))) return true;
    }
  }
  return false;
}

export interface FolderCompareRunHooks {
  signal?: AbortSignal;
  onProgress?: (done: number, total: number, currentRel: string) => void;
  /** Optional: fired after each side's folder scan finishes (scanned = item count of that side, rootsDone = 1|2) */
  onScanProgress?: (scanned: number, root: string, rootsDone: number) => void;
}

function createAbortError(): Error {
  const err = new Error('已取消扫描 / Comparison cancelled');
  err.name = 'AbortError';
  return err;
}

export async function compareFoldersWeb(
  leftRoot: string,
  rightRoot: string,
  opts: FolderCompareOptions,
  hooks?: FolderCompareRunHooks,
): Promise<FolderCompareResult> {
  const t0 = performance.now();
  const signal = hooks?.signal;
  if (signal?.aborted) throw createAbortError();
  let rootsDone = 0;
  const scanSide = async (root: string): Promise<WebFolderScanResult> => {
    const res = await scanFolderWeb(root, signal);
    rootsDone++;
    try {
      hooks?.onScanProgress?.(res.entries.size, root, rootsDone);
    } catch {
      // ignore consumer callback errors
    }
    return res;
  };
  const [lScan, rScan] = await Promise.all([scanSide(leftRoot), scanSide(rightRoot)]);
  const lm = lScan.entries;
  const rm = rScan.entries;
  const truncated = Boolean(lScan.truncated || rScan.truncated);
  if (signal?.aborted) throw createAbortError();

  const keys = Array.from(new Set([...lm.keys(), ...rm.keys()])).sort();
  const tolMs = (opts.timestampToleranceSecs ?? 2) * 1000;
  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);

  interface FilteredItem {
    rel: string;
    name: string;
    parentRel: string;
    depth: number;
    isDir: boolean;
    l?: WebFsItem;
    r?: WebFsItem;
    sameContent?: boolean;
    unreadable?: boolean;
    detail?: string | null;
  }

  const filtered: FilteredItem[] = [];
  const asyncCandidates: FilteredItem[] = [];

  for (const rel of keys) {
    const l = lm.get(rel);
    const r = rm.get(rel);
    const isDir = Boolean(l?.isDir || r?.isDir);
    const parts = rel.split('/');
    const depth = parts.length - 1;
    if (opts.maxDepth != null && depth >= opts.maxDepth) continue;
    const name = parts[parts.length - 1];
    if (excludeMasks.length > 0 && matchesCompiledMasks(rel, name, excludeMasks)) continue;
    if (!isDir && includeMasks.length > 0 && !matchesCompiledMasks(rel, name, includeMasks)) continue;
    const parentRel = parts.slice(0, -1).join('/');
    const item: FilteredItem = { rel, name, parentRel, depth, isDir, l, r };
    filtered.push(item);

    if (l && r && !isDir) {
      if (opts.criteria === 'timestampSize') {
        item.sameContent = l.size === r.size && Math.abs(l.modifiedMs - r.modifiedMs) <= tolMs;
      } else if (opts.criteria === 'crc32' && l.crc32 != null && r.crc32 != null) {
        item.sameContent = l.size === r.size && l.crc32 === r.crc32;
      } else if (opts.criteria !== 'rulesBased' && l.size !== r.size) {
        // Fast-path size pruning: differing byte sizes cannot have identical binary/hash content
        item.sameContent = false;
      } else if (l.size === 0 && r.size === 0) {
        item.sameContent = true;
      } else {
        asyncCandidates.push(item);
      }
    }
  }

  // Bounded worker pool with progress & cancellation support.
  // Archives: 2 workers; otherwise 6. Bytes-in-flight capped at ~64 MB to limit memory pressure.
  if (asyncCandidates.length > 0) {
    const total = asyncCandidates.length;
    let cursor = 0;
    let completed = 0;
    let lastEmit = 0;
    const archiveMode =
      isZipArchivePath(leftRoot) ||
      isZipArchivePath(rightRoot) ||
      asyncCandidates.some((c) => Boolean(c.l?.isArchiveEntry || c.r?.isArchiveEntry || c.l?.fullPath.includes('!/') || c.r?.fullPath.includes('!/')));
    const workerCount = Math.min(archiveMode ? 2 : 6, total);
    const MAX_INFLIGHT_BYTES = 64 * 1024 * 1024;
    let inflightBytes = 0;
    let waiters: Array<() => void> = [];
    const acquire = async (cost: number) => {
      while (inflightBytes > 0 && inflightBytes + cost > MAX_INFLIGHT_BYTES) {
        await new Promise<void>((resolve) => waiters.push(resolve));
        if (signal?.aborted) throw createAbortError();
      }
      inflightBytes += cost;
    };
    const release = (cost: number) => {
      inflightBytes -= cost;
      const wake = waiters;
      waiters = [];
      for (const w of wake) w();
    };

    const compareOne = async (item: FilteredItem, l: WebFsItem, r: WebFsItem): Promise<void> => {
      const big = Math.max(l.size, r.size) > LARGE_FILE_THRESHOLD_BYTES;
      const sliceable = canSliceReadWeb(l.fullPath) && canSliceReadWeb(r.fullPath);
      if (opts.criteria === 'rulesBased' && !big) {
        const bothDocs = Boolean(
          documentKindFromPath(l.fullPath) && documentKindFromPath(r.fullPath),
        );
        const [bl, br] = await Promise.all([
          readRawBytesWeb(l.fullPath),
          readRawBytesWeb(r.fullPath),
        ]);
        let bytesSame = bl.length === br.length;
        for (let i = 0; bytesSame && i < bl.length; i++) {
          if (bl[i] !== br[i]) bytesSame = false;
        }
        if (bytesSame) {
          item.sameContent = true;
          return;
        }
        const rulesOpts: TextDiffOptions = { ...opts.textRules, computeInline: false };
        if (bothDocs) {
          try {
            const [el, er] = await Promise.all([
              extractDocumentFromBytes(l.fullPath, bl),
              extractDocumentFromBytes(r.fullPath, br),
            ]);
            if (el && er) {
              const diff = diffTextsWeb(el.text, er.text, rulesOpts);
              const hunks = diff.stats.totalHunks;
              if (hunks === 0) {
                item.sameContent = true;
                item.detail = trWeb('文档正文按规则一致', 'Document body matches by rules');
              } else {
                item.sameContent = false;
                item.detail = trWeb(`${hunks} 处文档正文差异`, `${hunks} document body diff(s)`);
              }
              return;
            }
          } catch {
            // Fall back to binary comparison when extraction fails (e.g. encrypted/scanned PDF or .doc)
          }
          item.sameContent = false;
          item.detail = trWeb('二进制内容不同', 'Binary content differs');
          return;
        }
        if (isProbablyBinary(bl) || isProbablyBinary(br)) {
          item.sameContent = false;
          item.detail = trWeb('二进制内容不同', 'Binary content differs');
          return;
        }
        const tl = decodeTextWithEncoding(bl).text;
        const tr = decodeTextWithEncoding(br).text;
        const diff = diffTextsWeb(tl, tr, rulesOpts);
        const hunks = diff.stats.totalHunks;
        if (hunks === 0) {
          item.sameContent = true;
          item.detail = trWeb('按规则一致', 'Matches by rules');
        } else {
          item.sameContent = false;
          item.detail = trWeb(`${hunks} 处文本差异`, `${hunks} text diff(s)`);
        }
        return;
      }
      // binary / sha256 / crc32 (without index CRC) / huge rules-based files: byte equality
      if (big && sliceable) {
        item.sameContent = await compareFilesChunkedWeb(l.fullPath, r.fullPath, signal);
        return;
      }
      try {
        const [bl, br] = await Promise.all([readRawBytesWeb(l.fullPath), readRawBytesWeb(r.fullPath)]);
        let same = bl.length === br.length;
        for (let i = 0; same && i < bl.length; i++) {
          if (bl[i] !== br[i]) same = false;
        }
        item.sameContent = same;
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        if (!sliceable) throw err;
        item.sameContent = await compareFilesChunkedWeb(l.fullPath, r.fullPath, signal);
      }
    };

    const runWorker = async () => {
      while (true) {
        if (signal?.aborted) throw createAbortError();
        const idx = cursor++;
        if (idx >= total) break;
        const item = asyncCandidates[idx];
        const l = item.l!;
        const r = item.r!;
        const big = Math.max(l.size, r.size) > LARGE_FILE_THRESHOLD_BYTES;
        const sliceable = canSliceReadWeb(l.fullPath) && canSliceReadWeb(r.fullPath);
        const cost = big && sliceable ? SLICE_CHUNK_BYTES * 2 : Math.max(1, l.size + r.size);
        await acquire(cost);
        try {
          await compareOne(item, l, r);
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
          item.sameContent = false;
          item.unreadable = true;
        } finally {
          release(cost);
        }
        completed++;
        const now = performance.now();
        if (hooks?.onProgress && (completed === total || now - lastEmit >= 48)) {
          lastEmit = now;
          hooks.onProgress(completed, total, item.rel);
        }
      }
    };

    await Promise.all(Array.from({ length: workerCount }, () => runWorker()));
    if (signal?.aborted) throw createAbortError();
  }

  let entries: FolderEntryNode[] = [];
  for (const item of filtered) {
    const { rel, name, parentRel, depth, isDir, l, r } = item;
    let status: FolderDiffStatus = 'same';
    let detail: string | null = null;
    let contentDiff = false;
    if (l && r) {
      if (!isDir) {
        const sameContent = Boolean(item.sameContent);
        if (item.unreadable) {
          status = 'diff';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
          contentDiff = false;
        } else if (sameContent) {
          status = 'same';
          detail = item.detail ?? null;
        } else if (l.modifiedMs - r.modifiedMs > tolMs) {
          status = 'leftNewer';
          detail =
            item.detail ??
            (opts.criteria === 'timestampSize'
              ? l.size !== r.size
                ? trWeb('大小不同 · 左侧较新', 'Size differs · left newer')
                : trWeb('左侧较新', 'Left newer')
              : trWeb('二进制内容不同', 'Binary content differs'));
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else if (r.modifiedMs - l.modifiedMs > tolMs) {
          status = 'rightNewer';
          detail =
            item.detail ??
            (opts.criteria === 'timestampSize'
              ? l.size !== r.size
                ? trWeb('大小不同 · 右侧较新', 'Size differs · right newer')
                : trWeb('右侧较新', 'Right newer')
              : trWeb('二进制内容不同', 'Binary content differs'));
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else {
          status = 'diff';
          detail = item.detail ?? trWeb('内容不同', 'Content differs');
          contentDiff = true;
        }
      }
    } else if (l) {
      status = 'leftOrphan';
    } else {
      status = 'rightOrphan';
    }

    entries.push({
      relPath: rel,
      name,
      parentRel,
      depth,
      isDir,
      isArchive: !isDir && isZipArchivePath(name),
      status,
      left: l
        ? {
            fullPath: l.fullPath,
            size: l.size,
            modifiedMs: l.modifiedMs,
            isDir: l.isDir,
            isArchiveEntry: Boolean(l.isArchiveEntry),
            crc32: l.crc32 ?? null,
          }
        : null,
      right: r
        ? {
            fullPath: r.fullPath,
            size: r.size,
            modifiedMs: r.modifiedMs,
            isDir: r.isDir,
            isArchiveEntry: Boolean(r.isArchiveEntry),
            crc32: r.crc32 ?? null,
          }
        : null,
      detail,
      pairedRelPath: null,
      contentDiff,
      diffChildCount: 0,
    });
  }

  if (opts.ignoreEmptyDirs || includeMasks.length > 0) {
    const nonEmptyDirs = new Set<string>();
    for (const e of entries) {
      if (e.isDir) continue;
      let p = e.parentRel;
      while (p) {
        nonEmptyDirs.add(p);
        p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
      }
    }
    entries = entries.filter((e) => !e.isDir || nonEmptyDirs.has(e.relPath));
  }

  // Optional renamed/moved file detection before directory status bubbling
  const renamedPairs = opts.detectRenames ? await detectRenamesWeb(entries, signal) : 0;

  // Bubble child status, contentDiff & diffChildCount to parent dirs
  const dirAgg = new Map<string, FolderDiffStatus>();
  const dirContentDiff = new Set<string>();
  const dirDiffCount = new Map<string, number>();
  for (const e of entries) {
    if (e.isDir) continue;
    let p = e.parentRel;
    while (p) {
      const cur = dirAgg.get(p) ?? 'same';
      dirAgg.set(p, cur === 'same' ? e.status : cur === e.status || e.status === 'same' ? cur : 'diff');
      if (e.contentDiff) dirContentDiff.add(p);
      if (e.status !== 'same') dirDiffCount.set(p, (dirDiffCount.get(p) ?? 0) + 1);
      p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
    }
  }
  for (const e of entries) {
    if (e.isDir && e.left && e.right) {
      if (dirAgg.has(e.relPath)) e.status = dirAgg.get(e.relPath)!;
      if (dirContentDiff.has(e.relPath)) e.contentDiff = true;
      if (dirDiffCount.has(e.relPath)) e.diffChildCount = dirDiffCount.get(e.relPath)!;
    }
  }

  const stats = {
    totalItems: 0,
    sameFiles: 0,
    diffFiles: 0,
    contentDiffFiles: 0,
    leftNewerFiles: 0,
    rightNewerFiles: 0,
    leftOrphanFiles: 0,
    rightOrphanFiles: 0,
    renamedFiles: renamedPairs,
    totalLeftBytes: 0,
    totalRightBytes: 0,
    elapsedMs: Math.round(performance.now() - t0),
  };
  for (const e of entries) {
    if (e.isDir) continue;
    stats.totalItems++;
    stats.totalLeftBytes += e.left?.size ?? 0;
    stats.totalRightBytes += e.right?.size ?? 0;
    if (e.contentDiff) stats.contentDiffFiles++;
    if (e.status === 'same') stats.sameFiles++;
    else if (e.status === 'leftNewer') stats.leftNewerFiles++;
    else if (e.status === 'rightNewer') stats.rightNewerFiles++;
    else if (e.status === 'leftOrphan') stats.leftOrphanFiles++;
    else if (e.status === 'rightOrphan') stats.rightOrphanFiles++;
    else if (e.status === 'renamed') {
      // Pair count is tracked in `stats.renamedFiles` (matching Rust core).
    } else stats.diffFiles++;
  }

  return {
    leftRoot,
    rightRoot,
    leftIsArchive: isZipArchivePath(leftRoot),
    rightIsArchive: isZipArchivePath(rightRoot),
    entries,
    stats,
    ...(truncated ? { truncated: true } : {}),
  };
}

export async function planFolderSyncWeb(
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  opts: FolderCompareOptions,
): Promise<SyncPlan> {
  const cmp = await compareFoldersWeb(leftRoot, rightRoot, opts);
  const isTruncated = Boolean(cmp.truncated);
  const items: SyncActionItem[] = [];
  let copyToRightCount = 0;
  let copyToLeftCount = 0;
  let deleteLeftCount = 0;
  let deleteRightCount = 0;
  let conflictCount = 0;
  let totalTransferBytes = 0;

  const truncatedSkipReason = trWeb(
    '目录扫描因条目或深度上限被截断，出于安全已禁用镜像删除',
    'Directory listing was truncated — mirror deletion disabled for safety',
  );

  for (const e of cmp.entries) {
    if (e.isDir || e.status === 'same') continue;
    const ls = e.left?.size ?? 0;
    const rs = e.right?.size ?? 0;
    let action: SyncActionKind | null = null;
    let reason = '';
    let size = 0;

    if (preset === 'updateLeftToRight' && (e.status === 'leftOrphan' || e.status === 'leftNewer' || e.status === 'diff')) {
      action = 'copyLeftToRight'; size = ls; reason = trWeb('更新右侧', 'Update right');
    } else if (preset === 'updateRightToLeft' && (e.status === 'rightOrphan' || e.status === 'rightNewer' || e.status === 'diff')) {
      action = 'copyRightToLeft'; size = rs; reason = trWeb('更新左侧', 'Update left');
    } else if (preset === 'mirrorLeftToRight') {
      if (e.status === 'rightOrphan') {
        if (isTruncated) {
          action = 'skip'; size = rs; reason = truncatedSkipReason;
        } else {
          action = 'deleteRight'; size = rs; reason = trWeb('镜像删除右侧', 'Mirror: delete right');
        }
      } else {
        action = 'copyLeftToRight'; size = ls; reason = trWeb('镜像同步到右侧', 'Mirror to right');
      }
    } else if (preset === 'mirrorRightToLeft') {
      if (e.status === 'leftOrphan') {
        if (isTruncated) {
          action = 'skip'; size = ls; reason = truncatedSkipReason;
        } else {
          action = 'deleteLeft'; size = ls; reason = trWeb('镜像删除左侧', 'Mirror: delete left');
        }
      } else {
        action = 'copyRightToLeft'; size = rs; reason = trWeb('镜像同步到左侧', 'Mirror to left');
      }
    } else if (preset === 'twoWayUpdate') {
      if (e.status === 'leftOrphan' || e.status === 'leftNewer') {
        action = 'copyLeftToRight'; size = ls; reason = trWeb('双向同步 → 右侧', 'Two-way sync → right');
      } else if (e.status === 'rightOrphan' || e.status === 'rightNewer') {
        action = 'copyRightToLeft'; size = rs; reason = trWeb('双向同步 → 左侧', 'Two-way sync → left');
      } else {
        action = 'conflict'; size = Math.max(ls, rs); reason = trWeb('双方同时修改（冲突）', 'Changed on both sides (conflict)');
      }
    }
    if (action) {
      if (action === 'copyLeftToRight') { copyToRightCount++; totalTransferBytes += size; }
      else if (action === 'copyRightToLeft') { copyToLeftCount++; totalTransferBytes += size; }
      else if (action === 'deleteLeft') deleteLeftCount++;
      else if (action === 'deleteRight') deleteRightCount++;
      else if (action === 'conflict') conflictCount++;
      items.push({
        relPath: e.relPath,
        isDir: false,
        action,
        enabled: action !== 'conflict' && action !== 'skip',
        size,
        reason,
      });
    }
  }
  return {
    preset, leftRoot, rightRoot, items,
    copyToRightCount, copyToLeftCount, deleteLeftCount, deleteRightCount, conflictCount, totalTransferBytes,
    ...(isTruncated ? { truncated: true } : {}),
  };
}

export async function executeFolderSyncWeb(
  leftRoot: string,
  rightRoot: string,
  items: SyncActionItem[],
): Promise<SyncExecutionReport> {
  const report: SyncExecutionReport = { copiedFiles: 0, deletedItems: 0, skippedItems: 0, bytesTransferred: 0, errors: [] };
  const sepL = leftRoot.endsWith('/') ? '' : '/';
  const sepR = rightRoot.endsWith('/') ? '' : '/';
  const harmony = getHarmonyBridge();
  for (const item of items) {
    if (!item.enabled || item.action === 'skip' || item.action === 'conflict') {
      report.skippedItems++;
      continue;
    }
    const rel = String(item.relPath ?? '');
    if (
      !rel ||
      rel.includes('\0') ||
      rel.includes('\\') ||
      rel.startsWith('/') ||
      rel.split('/').some((seg) => seg === '..' || seg === '.')
    ) {
      report.errors.push(`非法相对路径 / Unsafe relative path: ${rel}`);
      continue;
    }
    const lp = `${leftRoot}${sepL}${rel}`;
    const rp = `${rightRoot}${sepR}${rel}`;
    try {
      if (item.action === 'copyLeftToRight') {
        if (harmony && !lp.startsWith('demo://')) {
          const ok = await harmony.copyFile(lp, rp);
          if (!ok) throw new Error('复制失败 / Copy failed');
        } else {
          const b = await readRawBytesWeb(lp);
          await writeRawBytesWeb(rp, b, false);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'copyRightToLeft') {
        if (harmony && !rp.startsWith('demo://')) {
          const ok = await harmony.copyFile(rp, lp);
          if (!ok) throw new Error('复制失败 / Copy failed');
        } else {
          const b = await readRawBytesWeb(rp);
          await writeRawBytesWeb(lp, b, false);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'deleteLeft') {
        if (harmony && !lp.startsWith('demo://')) {
          const ok = await harmony.deletePath(lp);
          if (!ok) throw new Error('删除失败 / Delete failed');
        } else {
          await deletePathWeb(lp);
        }
        report.deletedItems++;
      } else if (item.action === 'deleteRight') {
        if (harmony && !rp.startsWith('demo://')) {
          const ok = await harmony.deletePath(rp);
          if (!ok) throw new Error('删除失败 / Delete failed');
        } else {
          await deletePathWeb(rp);
        }
        report.deletedItems++;
      }
    } catch (err) {
      report.errors.push(`${item.relPath}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  return report;
}

// ---------- 3-Way Folder Merge Engine (Demo + HarmonyOS FS) ----------

function isLikelyTextBytes(bytes: Uint8Array): boolean {
  return !isProbablyBinary(bytes);
}

function isSafeRelPath(rel: string): boolean {
  return (
    Boolean(rel) &&
    !rel.includes('\0') &&
    !rel.includes('\\') &&
    !rel.startsWith('/') &&
    !rel.split('/').some((seg) => seg === '..' || seg === '.' || seg === '')
  );
}

export async function compareFoldersThreeWayWeb(
  leftRoot: string,
  baseRoot: string,
  rightRoot: string,
  opts: FolderCompareOptions,
  signal?: AbortSignal,
): Promise<FolderMergePlan> {
  const t0 = performance.now();
  if (signal?.aborted) throw createAbortError();
  const [lScan, bScan, rScan] = await Promise.all([
    scanFolderWeb(leftRoot, signal),
    scanFolderWeb(baseRoot, signal),
    scanFolderWeb(rightRoot, signal),
  ]);
  const lm = lScan.entries;
  const bm = bScan.entries;
  const rm = rScan.entries;
  const truncated = Boolean(lScan.truncated || bScan.truncated || rScan.truncated);
  const keys = Array.from(new Set([...lm.keys(), ...bm.keys(), ...rm.keys()])).sort();
  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);

  const filteredKeys: Array<{
    rel: string;
    name: string;
    parentRel: string;
    depth: number;
    l?: WebFsItem;
    b?: WebFsItem;
    r?: WebFsItem;
    isDir: boolean;
  }> = [];
  for (const rel of keys) {
    const l = lm.get(rel);
    const b = bm.get(rel);
    const r = rm.get(rel);
    const isDir = Boolean(l?.isDir || b?.isDir || r?.isDir);
    const parts = rel.split('/');
    const depth = parts.length - 1;
    if (opts.maxDepth != null && depth >= opts.maxDepth) continue;
    const name = parts[parts.length - 1];
    if (excludeMasks.length > 0 && matchesCompiledMasks(rel, name, excludeMasks)) continue;
    if (!isDir && includeMasks.length > 0 && !matchesCompiledMasks(rel, name, includeMasks)) continue;
    filteredKeys.push({
      rel,
      name,
      parentRel: parts.slice(0, -1).join('/'),
      depth,
      l,
      b,
      r,
      isDir,
    });
  }

  const MAX_TEXT_MERGE_BYTES = 4 * 1024 * 1024;
  const checkTwoFilesEqual = async (
    a: WebFsItem,
    b: WebFsItem,
  ): Promise<boolean | null> => {
    if (a.size !== b.size) return false;
    try {
      return await compareFilesChunkedWeb(a.fullPath, b.fullPath, signal);
    } catch (err) {
      if ((err as { name?: string })?.name === 'AbortError') throw err;
      return null;
    }
  };

  const probeIsText = async (entry: WebFsItem, isDocContainer: boolean): Promise<boolean> => {
    if (isDocContainer || entry.size > MAX_TEXT_MERGE_BYTES) return false;
    try {
      const src = await openByteSourceWeb(entry.fullPath, true);
      const head = await src.read(0, Math.min(8192, src.size));
      return isLikelyTextBytes(head);
    } catch {
      return false;
    }
  };

  const results: Array<FolderMergeEntry | undefined> = new Array(filteredKeys.length);
  const CONCURRENCY = 4;
  let nextIdx = 0;

  const evaluateItem = async (item: (typeof filteredKeys)[number]): Promise<FolderMergeEntry> => {
    if (signal?.aborted) throw createAbortError();
    const { rel, name, parentRel, depth, l, b, r, isDir } = item;
    let status: FolderMergeStatus = 'unchanged';
    let action: FolderMergeAction = 'skip';
    let isText = false;
    let autoMergeable: boolean | null = null;
    let detail: string | null = null;

    if (isDir) {
      if (l && b && r) {
        status = 'unchanged';
        action = 'skip';
      } else if (!b && l && r) {
        status = 'addedBothSame';
        action = 'takeLeft';
      } else if (!b && l) {
        status = 'addedLeft';
        action = 'takeLeft';
      } else if (!b && r) {
        status = 'addedRight';
        action = 'takeRight';
      } else if (b && !l && !r) {
        status = 'deletedBoth';
        action = 'delete';
      } else if (b && !l && r) {
        status = 'deletedLeft';
        action = 'delete';
      } else if (b && l && !r) {
        status = 'deletedRight';
        action = 'delete';
      }
    } else {
      const isDocContainer = documentKindFromPath(rel) !== null;
      const presentCount = (l ? 1 : 0) + (b ? 1 : 0) + (r ? 1 : 0);
      if (presentCount === 1 || (!l && !r && b)) {
        const lone = l ?? r ?? b;
        if (lone) {
          isText = await probeIsText(lone, isDocContainer);
        }
        if (!b && l) {
          status = 'addedLeft';
          action = 'takeLeft';
        } else if (!b && r) {
          status = 'addedRight';
          action = 'takeRight';
        } else if (b && !l && !r) {
          status = 'deletedBoth';
          action = 'delete';
        }
      } else if (b && l && r) {
        // Streaming size-pruned equality checks work on files >64 MB without loading full buffers into RAM.
        const [lEqB, rEqB] = await Promise.all([
          checkTwoFilesEqual(l, b),
          checkTwoFilesEqual(r, b),
        ]);
        if (lEqB === null || rEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqB && rEqB) {
          status = 'unchanged';
          action = 'takeBase';
          isText = await probeIsText(l, isDocContainer);
        } else if (!lEqB && rEqB) {
          status = 'changedLeft';
          action = 'takeLeft';
          isText = await probeIsText(l, isDocContainer);
        } else if (lEqB && !rEqB) {
          status = 'changedRight';
          action = 'takeRight';
          isText = await probeIsText(r, isDocContainer);
        } else {
          const lEqR = await checkTwoFilesEqual(l, r);
          if (lEqR === null) {
            status = 'conflict';
            autoMergeable = false;
            action = 'unresolved';
            detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
          } else if (lEqR) {
            status = 'changedBothSame';
            action = 'takeLeft';
            isText = await probeIsText(l, isDocContainer);
          } else {
            status = 'conflict';
            const canTextMerge =
              !isDocContainer &&
              l.size <= MAX_TEXT_MERGE_BYTES &&
              b.size <= MAX_TEXT_MERGE_BYTES &&
              r.size <= MAX_TEXT_MERGE_BYTES;
            if (canTextMerge) {
              const [lb, bb, rb] = await Promise.all([
                readRawBytesWeb(l.fullPath).catch(() => null),
                readRawBytesWeb(b.fullPath).catch(() => null),
                readRawBytesWeb(r.fullPath).catch(() => null),
              ]);
              if (lb && bb && rb && isLikelyTextBytes(lb) && isLikelyTextBytes(bb) && isLikelyTextBytes(rb)) {
                isText = true;
                const mergeRes = mergeThreeWayWeb(decUtf8(lb), decUtf8(bb), decUtf8(rb));
                autoMergeable = mergeRes.conflictCount === 0;
                action = autoMergeable ? 'mergeText' : 'unresolved';
                detail = autoMergeable
                  ? trWeb(
                      `可自动三路文本合并（${mergeRes.autoMergedCount} 处非重叠改动）`,
                      `Auto-mergeable (${mergeRes.autoMergedCount} non-overlapping changes)`,
                    )
                  : trWeb(
                      `存在 ${mergeRes.conflictCount} 处文本冲突`,
                      `${mergeRes.conflictCount} text conflict(s)`,
                    );
              } else {
                autoMergeable = false;
                action = 'unresolved';
                detail = trWeb('两侧二进制文件同时改动', 'Binary file changed on both sides');
              }
            } else {
              autoMergeable = false;
              action = 'unresolved';
              detail = isDocContainer
                ? trWeb(
                    '两侧文档文件同时改动，请手动选择保留版本',
                    'Document file changed on both sides; choose a version to keep',
                  )
                : trWeb('两侧文件同时改动（大文件或二进制）', 'File changed on both sides (large or binary)');
            }
          }
        }
      } else if (!b && l && r) {
        const lEqR = await checkTwoFilesEqual(l, r);
        isText = await probeIsText(l, isDocContainer);
        if (lEqR === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqR) {
          status = 'addedBothSame';
          action = 'takeLeft';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb(
            '两侧同时新增同名但内容不同的文件',
            'Added on both sides with different content',
          );
        }
      } else if (b && !l && r) {
        const rEqB = await checkTwoFilesEqual(r, b);
        isText = await probeIsText(r, isDocContainer);
        if (rEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (rEqB) {
          status = 'deletedLeft';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('左侧删除但右侧有修改', 'Deleted on left, modified on right');
        }
      } else if (b && l && !r) {
        const lEqB = await checkTwoFilesEqual(l, b);
        isText = await probeIsText(l, isDocContainer);
        if (lEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqB) {
          status = 'deletedRight';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('右侧删除但左侧有修改', 'Deleted on right, modified on left');
        }
      }
    }

    return {
      relPath: rel,
      name,
      parentRel,
      depth,
      isDir,
      status,
      action,
      left: l ? { fullPath: l.fullPath, size: l.size, modifiedMs: l.modifiedMs, isDir: l.isDir, isArchiveEntry: false } : null,
      base: b ? { fullPath: b.fullPath, size: b.size, modifiedMs: b.modifiedMs, isDir: b.isDir, isArchiveEntry: false } : null,
      right: r ? { fullPath: r.fullPath, size: r.size, modifiedMs: r.modifiedMs, isDir: r.isDir, isArchiveEntry: false } : null,
      isText,
      autoMergeable,
      detail,
    };
  };

  const workerCount = Math.min(CONCURRENCY, Math.max(1, filteredKeys.length));
  await Promise.all(
    Array.from({ length: workerCount }, async () => {
      while (true) {
        if (signal?.aborted) throw createAbortError();
        const idx = nextIdx++;
        if (idx >= filteredKeys.length) break;
        results[idx] = await evaluateItem(filteredKeys[idx]);
      }
    }),
  );

  const entries: FolderMergeEntry[] = [];
  const stats: FolderMergeStats = {
    totalFiles: 0,
    unchanged: 0,
    changedLeft: 0,
    changedRight: 0,
    changedBothSame: 0,
    conflicts: 0,
    addedLeft: 0,
    addedRight: 0,
    addedBothSame: 0,
    deletedLeft: 0,
    deletedRight: 0,
    deletedBoth: 0,
    autoMergeableConflicts: 0,
    elapsedMs: 0,
  };
  for (const entry of results) {
    if (!entry) continue;
    entries.push(entry);
    if (!entry.isDir) {
      stats.totalFiles++;
      if (entry.status === 'unchanged') stats.unchanged++;
      else if (entry.status === 'changedLeft') stats.changedLeft++;
      else if (entry.status === 'changedRight') stats.changedRight++;
      else if (entry.status === 'changedBothSame') stats.changedBothSame++;
      else if (entry.status === 'conflict') {
        stats.conflicts++;
        if (entry.autoMergeable) stats.autoMergeableConflicts++;
      } else if (entry.status === 'addedLeft') stats.addedLeft++;
      else if (entry.status === 'addedRight') stats.addedRight++;
      else if (entry.status === 'addedBothSame') stats.addedBothSame++;
      else if (entry.status === 'deletedLeft') stats.deletedLeft++;
      else if (entry.status === 'deletedRight') stats.deletedRight++;
      else if (entry.status === 'deletedBoth') stats.deletedBoth++;
    }
  }

  stats.elapsedMs = Math.round(performance.now() - t0);
  return {
    leftRoot,
    baseRoot,
    rightRoot,
    entries,
    stats,
    permanentDelete: false,
    ...(truncated ? { truncated: true } : {}),
  };
}

export async function executeFolderMergeWeb(
  plan: FolderMergePlan,
  outputDir: string,
): Promise<FolderMergeReport> {
  const cleanOut = outputDir.replace(/\/+$/, '');
  const report: FolderMergeReport = {
    outputRoot: cleanOut,
    writtenFiles: 0,
    autoMergedFiles: 0,
    deletedItems: 0,
    createdDirs: 0,
    skippedItems: 0,
    bytesWritten: 0,
    conflicts: [],
    errors: [],
  };

  const pendingDeletes: FolderMergeEntry[] = [];
  const retainedDirs = new Set<string>();
  const markRetainedAncestors = (rel: string) => {
    let cur = rel;
    while (cur.includes('/')) {
      cur = cur.slice(0, cur.lastIndexOf('/'));
      retainedDirs.add(cur);
    }
  };

  for (const e of plan.entries) {
    if (!isSafeRelPath(e.relPath)) {
      report.errors.push(`非法相对路径 / Unsafe relative path: ${e.relPath}`);
      continue;
    }
    const targetPath = `${cleanOut}/${e.relPath}`;
    if (e.action === 'skip') {
      report.skippedItems++;
      continue;
    }
    if (e.action === 'delete') {
      pendingDeletes.push(e);
      continue;
    }
    markRetainedAncestors(e.relPath);
    if (e.isDir) retainedDirs.add(e.relPath);

    if (e.action === 'unresolved') {
      report.conflicts.push({
        relPath: e.relPath,
        reason: e.detail || trWeb('未解决的三方合并冲突', 'Unresolved three-way merge conflict'),
        leftPath: e.left?.fullPath ?? null,
        basePath: e.base?.fullPath ?? null,
        rightPath: e.right?.fullPath ?? null,
        outputPath: targetPath,
        isText: e.isText,
      });
      continue;
    }
    if (e.isDir) {
      const parts = e.relPath.split('/').filter(Boolean);
      let curParent = cleanOut;
      for (const part of parts) {
        try {
          await createDirPathWeb(curParent, part);
        } catch {
          // directory may already exist
        }
        curParent = `${curParent}/${part}`;
      }
      report.createdDirs++;
      continue;
    }
    try {
      if (e.action === 'takeLeft' && e.left) {
        const bytes = await readRawBytesWeb(e.left.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'takeRight' && e.right) {
        const bytes = await readRawBytesWeb(e.right.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'takeBase' && e.base) {
        const bytes = await readRawBytesWeb(e.base.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'mergeText' && e.left && e.base && e.right) {
        if (documentKindFromPath(e.relPath)) {
          report.conflicts.push({
            relPath: e.relPath,
            reason: trWeb(
              '文档容器文件不支持自动纯文本合并，请显式选择保留左侧、右侧或基准版本',
              'Document container files cannot be auto-merged as plain text; choose Take Left, Take Right, or Take Base',
            ),
            leftPath: e.left.fullPath,
            basePath: e.base.fullPath,
            rightPath: e.right.fullPath,
            outputPath: targetPath,
            isText: false,
          });
          continue;
        }
        const [ld, bd, rd] = await Promise.all([
          readTextFileWeb(e.left.fullPath),
          readTextFileWeb(e.base.fullPath),
          readTextFileWeb(e.right.fullPath),
        ]);
        const merged = mergeThreeWayWeb(ld.content, bd.content, rd.content);
        if (merged.conflictCount > 0) {
          report.conflicts.push({
            relPath: e.relPath,
            reason: trWeb(
              `自动合并存在 ${merged.conflictCount} 处冲突`,
              `Auto-merge has ${merged.conflictCount} conflict(s)`,
            ),
            leftPath: e.left.fullPath,
            basePath: e.base.fullPath,
            rightPath: e.right.fullPath,
            outputPath: targetPath,
            isText: true,
          });
        } else {
          const bytes = encUtf8(merged.mergedText);
          await writeRawBytesWeb(targetPath, bytes, false);
          report.writtenFiles++;
          report.autoMergedFiles++;
          report.bytesWritten += bytes.length;
        }
      } else {
        report.skippedItems++;
      }
    } catch (err) {
      report.errors.push(`${e.relPath}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  // Execute deletions deepest-first so children are removed before parents and already-deleted subtrees are skipped
  const slashCount = (p: string): number => {
    let n = 0;
    for (let i = 0; i < p.length; i++) if (p[i] === '/') n++;
    return n;
  };
  pendingDeletes.sort(
    (a, b) =>
      slashCount(b.relPath) - slashCount(a.relPath) ||
      Number(a.isDir) - Number(b.isDir) ||
      b.relPath.length - a.relPath.length ||
      b.relPath.localeCompare(a.relPath),
  );
  const deletedDirs = new Set<string>();
  const hasDeletedAncestor = (rel: string): boolean => {
    let cur = rel;
    while (cur.includes('/')) {
      cur = cur.slice(0, cur.lastIndexOf('/'));
      if (deletedDirs.has(cur)) return true;
    }
    return false;
  };
  for (const e of pendingDeletes) {
    if (hasDeletedAncestor(e.relPath)) {
      continue;
    }
    if (e.isDir && retainedDirs.has(e.relPath)) {
      report.skippedItems++;
      continue;
    }
    const targetPath = `${cleanOut}/${e.relPath}`;
    if (e.isDir) {
      try {
        await deletePathWeb(targetPath);
        deletedDirs.add(e.relPath);
        report.deletedItems++;
      } catch {
        // ignore if absent in outputDir
      }
    } else {
      try {
        await deletePathWeb(targetPath);
        report.deletedItems++;
      } catch (err) {
        report.errors.push(`${e.relPath}: ${err instanceof Error ? err.message : String(err)}`);
      }
    }
  }

  return report;
}

// ---------- Table Compare Engine ----------

function parseCsvText(text: string, delimiter?: string | null): string[][] {
  const nlIdx = text.indexOf('\n');
  const firstLine = nlIdx >= 0 ? text.slice(0, nlIdx) : text;
  const delim =
    delimiter === '\\t' || delimiter === 'tab'
      ? '\t'
      : delimiter || (firstLine.includes('\t') ? '\t' : ',');
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let inQuotes = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (inQuotes) {
      if (ch === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (ch === '"') inQuotes = false;
      else field += ch;
    } else if (ch === '"' && field.length === 0) {
      inQuotes = true;
    } else if (ch === delim) {
      row.push(field);
      field = '';
    } else if (ch === '\r') {
      // skip
    } else if (ch === '\n') {
      row.push(field);
      rows.push(row);
      row = [];
      field = '';
    } else {
      field += ch;
    }
  }
  if (field.length > 0 || row.length > 0) {
    row.push(field);
    rows.push(row);
  }
  return rows.filter((r) => !(r.length === 1 && r[0] === ''));
}

interface ParsedTableMatrix {
  headers: string[];
  rows: string[][];
  sheets: string[];
  activeSheet: string | null;
}

function matrixFromGrid(all: string[][], hasHeader: boolean): { headers: string[]; rows: string[][] } {
  if (all.length === 0) return { headers: [], rows: [] };
  if (hasHeader) return { headers: all[0], rows: all.slice(1) };
  let cols = 0;
  for (let i = 0; i < all.length; i++) {
    if (all[i].length > cols) cols = all[i].length;
  }
  return { headers: Array.from({ length: cols }, (_, i) => `Col ${i + 1}`), rows: all };
}

function parseTableTextToMatrix(
  txt: string,
  isJson: boolean,
  opts: TableCompareOptions,
): ParsedTableMatrix {
  if (isJson) {
    const parsed: unknown = JSON.parse(txt.trim() || '[]');
    const arr: Array<Record<string, unknown>> = Array.isArray(parsed)
      ? parsed.filter((x): x is Record<string, unknown> => x !== null && typeof x === 'object')
      : parsed !== null && typeof parsed === 'object'
        ? [parsed as Record<string, unknown>]
        : [];
    const headers: string[] = [];
    const seen = new Set<string>();
    for (const obj of arr) {
      for (const k of Object.keys(obj)) {
        if (!seen.has(k)) {
          seen.add(k);
          headers.push(k);
        }
      }
    }
    const rows = arr.map((obj) =>
      headers.map((h) => {
        const val = obj[h];
        if (val == null) return '';
        return typeof val === 'object' ? JSON.stringify(val) : String(val);
      }),
    );
    return { headers, rows, sheets: [], activeSheet: null };
  }
  const all = parseCsvText(txt, opts.delimiter);
  const { headers, rows } = matrixFromGrid(all, opts.hasHeader);
  return { headers, rows, sheets: [], activeSheet: null };
}

function compareTableMatricesWeb(
  l: ParsedTableMatrix,
  r: ParsedTableMatrix,
  opts: TableCompareOptions,
): TableCompareResult {

  const ignoredSet = new Set<number>(opts.ignoredColumns ?? []);
  const keySet = new Set<number>(opts.keyColumns ?? []);
  const alignedByHeader = Boolean(opts.alignByHeader && opts.hasHeader);

  let headers: string[] = [];
  let columns: TableColumnInfo[] = [];
  let leftColMap: Array<number | null> = [];
  let rightColMap: Array<number | null> = [];

  if (alignedByHeader) {
    const rMap = new Map<string, number>();
    r.headers.forEach((h, idx) => {
      const k = opts.ignoreCase ? h.trim().toLowerCase() : h.trim();
      if (!rMap.has(k)) rMap.set(k, idx);
    });
    const usedR = new Set<number>();
    l.headers.forEach((h, li) => {
      const k = opts.ignoreCase ? h.trim().toLowerCase() : h.trim();
      const ri = rMap.has(k) && !usedR.has(rMap.get(k)!) ? rMap.get(k)! : null;
      if (ri !== null) usedR.add(ri);
      const colIdx = headers.length;
      headers.push(h || `Col ${colIdx + 1}`);
      leftColMap.push(li);
      rightColMap.push(ri);
      columns.push({
        name: headers[colIdx],
        leftIndex: li,
        rightIndex: ri,
        ignored: ignoredSet.has(colIdx),
        isKey: keySet.has(colIdx),
      });
    });
    r.headers.forEach((h, ri) => {
      if (usedR.has(ri)) return;
      const colIdx = headers.length;
      headers.push(h || `Col ${colIdx + 1}`);
      leftColMap.push(null);
      rightColMap.push(ri);
      columns.push({
        name: headers[colIdx],
        leftIndex: null,
        rightIndex: ri,
        ignored: ignoredSet.has(colIdx),
        isKey: keySet.has(colIdx),
      });
    });
  } else {
    let cols = Math.max(l.headers.length, r.headers.length);
    for (let i = 0; i < l.rows.length; i++) {
      if (l.rows[i].length > cols) cols = l.rows[i].length;
    }
    for (let i = 0; i < r.rows.length; i++) {
      if (r.rows[i].length > cols) cols = r.rows[i].length;
    }
    headers = Array.from({ length: cols }, (_, i) => l.headers[i] || r.headers[i] || `Col ${i + 1}`);
    leftColMap = Array.from({ length: cols }, (_, i) => i);
    rightColMap = Array.from({ length: cols }, (_, i) => i);
    columns = headers.map((name, i) => ({
      name,
      leftIndex: i,
      rightIndex: i,
      ignored: ignoredSet.has(i),
      isKey: keySet.has(i),
    }));
  }

  const cols = headers.length;

  const eq = (a: string, b: string) => {
    let sa = opts.ignoreWhitespace ? a.trim() : a;
    let sb = opts.ignoreWhitespace ? b.trim() : b;
    if (opts.numericTolerance != null) {
      const fa = Number(sa);
      const fb = Number(sb);
      if (!Number.isNaN(fa) && !Number.isNaN(fb) && sa.trim() !== '' && sb.trim() !== '') {
        if (Math.abs(fa - fb) <= opts.numericTolerance) return true;
      }
    }
    if (opts.ignoreCase) { sa = sa.toLowerCase(); sb = sb.toLowerCase(); }
    return sa === sb;
  };

  const getCell = (row: string[], map: Array<number | null>, c: number): string => {
    const srcIdx = map[c];
    return srcIdx == null ? '' : (row[srcIdx] ?? '');
  };

  const aligned: TableAlignedRow[] = [];
  const stats = { totalRows: 0, sameRows: 0, diffRows: 0, leftOnlyRows: 0, rightOnlyRows: 0, diffCells: 0 };

  const pushPair = (li: [number, string[]] | null, ri: [number, string[]] | null, keyLabel: string | null) => {
    const cells: TableCellDiff[] = [];
    if (li && ri) {
      let diffC = 0;
      for (let c = 0; c < cols; c++) {
        const lv = getCell(li[1], leftColMap, c);
        const rv = getCell(ri[1], rightColMap, c);
        const isEq = ignoredSet.has(c) || eq(lv, rv);
        if (!isEq) diffC++;
        cells.push({ left: lv, right: rv, equal: isEq });
      }
      if (diffC === 0) stats.sameRows++;
      else { stats.diffRows++; stats.diffCells += diffC; }
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: ri[0], status: diffC === 0 ? 'same' : 'diff', keyLabel, cells });
    } else if (li) {
      for (let c = 0; c < cols; c++) cells.push({ left: getCell(li[1], leftColMap, c), right: null, equal: ignoredSet.has(c) });
      stats.leftOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: null, status: 'leftOnly', keyLabel, cells });
    } else if (ri) {
      for (let c = 0; c < cols; c++) cells.push({ left: null, right: getCell(ri[1], rightColMap, c), equal: ignoredSet.has(c) });
      stats.rightOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: null, rightRowNo: ri[0], status: 'rightOnly', keyLabel, cells });
    }
  };

  if (opts.keyColumns && opts.keyColumns.length > 0) {
    const makeKey = (row: string[], map: Array<number | null>) =>
      opts.keyColumns
        .map((c) => {
          const raw = getCell(row, map, c);
          const v = opts.ignoreWhitespace ? raw.trim() : raw;
          return opts.ignoreCase ? v.toLowerCase() : v;
        })
        .join(' | ');
    const lb = new Map<string, Array<[number, string[]]>>();
    const rb = new Map<string, Array<[number, string[]]>>();
    const order: string[] = [];
    l.rows.forEach((row, idx) => {
      const k = makeKey(row, leftColMap);
      if (!lb.has(k)) { lb.set(k, []); order.push(k); }
      lb.get(k)!.push([idx + 1, row]);
    });
    r.rows.forEach((row, idx) => {
      const k = makeKey(row, rightColMap);
      if (!lb.has(k) && !rb.has(k)) order.push(k);
      if (!rb.has(k)) rb.set(k, []);
      rb.get(k)!.push([idx + 1, row]);
    });
    for (const k of order) {
      const la = lb.get(k) ?? [];
      const ra = rb.get(k) ?? [];
      const maxP = Math.max(la.length, ra.length);
      for (let i = 0; i < maxP; i++) pushPair(la[i] ?? null, ra[i] ?? null, k);
    }
  } else if (l.rows.length + r.rows.length <= 20_000) {
    // Keyless Myers row alignment so inserting/deleting rows in the middle keeps subsequent rows aligned
    const makeRowSig = (row: string[], map: Array<number | null>) => {
      const parts: string[] = [];
      for (let c = 0; c < cols; c++) {
        if (ignoredSet.has(c)) continue;
        const raw = getCell(row, map, c);
        const v = opts.ignoreWhitespace ? raw.trim() : raw;
        parts.push(opts.ignoreCase ? v.toLowerCase() : v);
      }
      return parts.join('\u001F');
    };
    const lSigs = l.rows.map((row) => makeRowSig(row, leftColMap));
    const rSigs = r.rows.map((row) => makeRowSig(row, rightColMap));
    const { ops } = lcsDiffOps(lSigs, rSigs, 'myers');
    for (const op of ops) {
      if (op.type === 'equal') {
        for (let k = 0; k < op.a1 - op.a0; k++) {
          const li = op.a0 + k;
          const ri = op.b0 + k;
          pushPair([li + 1, l.rows[li]], [ri + 1, r.rows[ri]], null);
        }
      } else if (op.type === 'delete') {
        for (let li = op.a0; li < op.a1; li++) {
          pushPair([li + 1, l.rows[li]], null, null);
        }
      } else if (op.type === 'insert') {
        for (let ri = op.b0; ri < op.b1; ri++) {
          pushPair(null, [ri + 1, r.rows[ri]], null);
        }
      } else {
        const lenA = op.a1 - op.a0;
        const lenB = op.b1 - op.b0;
        const paired = Math.min(lenA, lenB);
        for (let k = 0; k < paired; k++) {
          pushPair([op.a0 + k + 1, l.rows[op.a0 + k]], [op.b0 + k + 1, r.rows[op.b0 + k]], null);
        }
        for (let k = paired; k < lenA; k++) {
          pushPair([op.a0 + k + 1, l.rows[op.a0 + k]], null, null);
        }
        for (let k = paired; k < lenB; k++) {
          pushPair(null, [op.b0 + k + 1, r.rows[op.b0 + k]], null);
        }
      }
    }
  } else {
    const maxR = Math.max(l.rows.length, r.rows.length);
    for (let i = 0; i < maxR; i++) {
      pushPair(l.rows[i] ? [i + 1, l.rows[i]] : null, r.rows[i] ? [i + 1, r.rows[i]] : null, null);
    }
  }
  stats.totalRows = aligned.length;
  return {
    headers,
    leftSheets: l.sheets,
    rightSheets: r.sheets,
    activeLeftSheet: l.activeSheet,
    activeRightSheet: r.activeSheet,
    rows: aligned,
    stats,
    columns,
    alignedByHeader,
  };
}

export function compareTableTextsWeb(
  leftText: string,
  rightText: string,
  isJson: boolean,
  opts: TableCompareOptions,
): TableCompareResult {
  const l = parseTableTextToMatrix(leftText, isJson, opts);
  const r = parseTableTextToMatrix(rightText, isJson, opts);
  return compareTableMatricesWeb(l, r, opts);
}

export async function compareTableFilesWeb(
  leftPath: string,
  rightPath: string,
  opts: TableCompareOptions,
): Promise<TableCompareResult> {
  const loadSide = async (path: string, requestedSheet?: string | null): Promise<ParsedTableMatrix> => {
    if (isXlsxPath(path)) {
      await assertFullReadableWeb(path);
      const bytes = await readRawBytesWeb(path);
      const parsed = await parseXlsxSheet(bytes, requestedSheet);
      const { headers, rows } = matrixFromGrid(parsed.rows, opts.hasHeader);
      return {
        headers,
        rows,
        sheets: parsed.sheetNames,
        activeSheet: parsed.activeSheet,
      };
    }
    const doc = await readTextFileWeb(path);
    return parseTableTextToMatrix(doc.content, path.toLowerCase().endsWith('.json'), opts);
  };
  const [l, r] = await Promise.all([
    loadSide(leftPath, opts.leftSheet),
    loadSide(rightPath, opts.rightSheet),
  ]);
  return compareTableMatricesWeb(l, r, opts);
}

export function exportTableDiffHtmlWeb(
  result: TableCompareResult,
  leftLabel: string,
  rightLabel: string,
  onlyDiffs: boolean,
): string {
  const esc = (s: string) =>
    s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const docTitle = t('reportTableTitle');
  const headingPrefix = t('reportTableHeading');
  const statusMap: Record<string, string> = {
    same: trWeb('相同', 'Same'),
    diff: trWeb('差异', 'Diff'),
    leftOnly: trWeb('仅左侧', 'Left Only'),
    rightOnly: trWeb('仅右侧', 'Right Only'),
  };
  const rows = onlyDiffs ? result.rows.filter((r) => r.status !== 'same') : result.rows;
  const baseHeaders = [t('reportColStatus'), t('reportColLeftRow'), t('reportColRightRow')];
  const ths = [...baseHeaders, ...result.headers].map((h) => `<th>${esc(h)}</th>`).join('');
  const s = result.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>总行数：<strong>${s.totalRows}</strong></span><span>相同：<strong>${s.sameRows}</strong></span><span>差异行：<strong>${s.diffRows}</strong></span><span>仅左侧：<strong>${s.leftOnlyRows}</strong></span><span>仅右侧：<strong>${s.rightOnlyRows}</strong></span><span>差异单元格：<strong>${s.diffCells}</strong></span></div>`,
    `<div class="summary"><span>Total Rows: <strong>${s.totalRows}</strong></span><span>Same: <strong>${s.sameRows}</strong></span><span>Diff Rows: <strong>${s.diffRows}</strong></span><span>Left Only: <strong>${s.leftOnlyRows}</strong></span><span>Right Only: <strong>${s.rightOnlyRows}</strong></span><span>Diff Cells: <strong>${s.diffCells}</strong></span></div>`,
  );
  const trs = rows
    .map((r) => {
      const tds = r.cells
        .map((c) => {
          const val = c.equal ? (c.left ?? c.right ?? '') : `${c.left ?? ''} ⇒ ${c.right ?? ''}`;
          return `<td class="${c.equal ? '' : 'diff'}">${esc(val)}</td>`;
        })
        .join('');
      const stLabel = statusMap[r.status] ?? r.status;
      return `<tr class="${esc(r.status)}"><td>${esc(stLabel)}</td><td>${r.leftRowNo ?? ''}</td><td>${r.rightRowNo ?? ''}</td>${tds}</tr>`;
    })
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(docTitle)}</title><style>body{font-family:sans-serif;background:#f7f9fc;color:#1e2430;margin:0;padding:16px}h2{margin:0 0 10px 0;font-size:18px}.summary{display:flex;flex-wrap:wrap;gap:14px;margin-bottom:12px;padding:8px 12px;background:#eef2f7;border:1px solid #dfe4ee;border-radius:6px;font-size:12.5px}table{width:100%;border-collapse:collapse;background:#fff}th,td{border:1px solid #dfe4ee;padding:5px 8px;font-size:12px;text-align:left}th{background:#eef2f7}td.diff{background:#ffeff1;color:#cf222e}tr.leftOnly td{background:#fff8e6}tr.rightOnly td{background:#eafaf1}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#e2e8f0}.summary{background:#23262e;border-color:#323642}table{background:#1e2028}th,td{border-color:#323642}th{background:#262933;color:#f1f5f9}td.diff{background:rgba(239,68,68,.22);color:#fca5a5}tr.leftOnly td{background:rgba(245,158,11,.14)}tr.rightOnly td{background:rgba(16,185,129,.14)}}</style></head><body><h2>${esc(headingPrefix)}: ${esc(leftLabel)} ⇄ ${esc(rightLabel)}</h2>${summaryHtml}<table><thead><tr>${ths}</tr></thead><tbody>${trs}</tbody></table></body></html>`;
}

export async function saveTableCellEditsWeb(
  path: string,
  delimiter: string | null,
  hasHeader: boolean,
  edits: TableCellEdit[],
): Promise<number> {
  if (!edits || edits.length === 0) return 0;
  const lower = path.toLowerCase();
  if (lower.endsWith('.xlsx') || lower.endsWith('.xls') || lower.endsWith('.ods') || lower.endsWith('.json')) {
    throw new Error('仅支持直接写回 CSV / TSV 表格文件 / Direct cell save is supported for CSV / TSV files');
  }
  const doc = await readTextFileWeb(path);
  const delim = delimiter === '\\t' || delimiter === 'tab'
    ? '\t'
    : delimiter || (doc.content.split('\n')[0]?.includes('\t') ? '\t' : ',');
  const rows = parseCsvText(doc.content, delim);
  const headerOffset = hasHeader ? 1 : 0;
  let applied = 0;
  for (const edit of edits) {
    const rawIdx = headerOffset + Math.max(0, edit.rowNo - 1);
    if (rawIdx < 0 || rawIdx >= rows.length || edit.column < 0) continue;
    while (rows[rawIdx].length <= edit.column) {
      rows[rawIdx].push('');
    }
    rows[rawIdx][edit.column] = edit.value;
    applied++;
  }
  const serializeCell = (cell: string): string => {
    if (cell.includes('"') || cell.includes(delim) || cell.includes('\n') || cell.includes('\r')) {
      return `"${cell.replace(/"/g, '""')}"`;
    }
    return cell;
  };
  const serialized = rows.map((r) => r.map(serializeCell).join(delim)).join('\n');
  await saveTextFileWeb(path, serialized, doc.encoding || 'UTF-8', doc.lineEnding || 'LF', doc.hasBom);
  return applied;
}

// ---------- Hex Compare Engine ----------

const MAX_HEX_DIFF_RANGES = 200000;

export async function scanHexDiffWeb(leftPath: string, rightPath: string): Promise<HexScanSummary> {
  const [ls, rs] = await Promise.all([openByteSourceWeb(leftPath), openByteSourceWeb(rightPath)]);
  const maxSize = Math.max(ls.size, rs.size);
  let diffBytes = 0;
  const diffRanges: HexDiffRange[] = [];
  let truncatedRanges = false;
  let start: number | null = null;
  const pushRange = (s: number, len: number) => {
    if (diffRanges.length < MAX_HEX_DIFF_RANGES) diffRanges.push({ startOffset: s, length: len });
    else truncatedRanges = true;
  };
  for (let base = 0; base < maxSize; base += SLICE_CHUNK_BYTES) {
    const len = Math.min(SLICE_CHUNK_BYTES, maxSize - base);
    const [lb, rb] = await Promise.all([
      base < ls.size ? ls.read(base, len) : Promise.resolve(new Uint8Array()),
      base < rs.size ? rs.read(base, len) : Promise.resolve(new Uint8Array()),
    ]);
    for (let k = 0; k < len; k++) {
      const l = k < lb.length ? lb[k] : -1;
      const r = k < rb.length ? rb[k] : -1;
      if (l !== r) {
        diffBytes++;
        if (start === null) start = base + k;
      } else if (start !== null) {
        pushRange(start, base + k - start);
        start = null;
      }
    }
  }
  if (start !== null) pushRange(start, maxSize - start);
  return { leftSize: ls.size, rightSize: rs.size, maxSize, diffBytes, diffRanges, truncatedRanges };
}

export async function readHexPageWeb(
  leftPath: string,
  rightPath: string,
  offset: number,
  pageSize: number,
): Promise<HexPageResult> {
  const harmony = getHarmonyBridge();
  if (
    harmony &&
    typeof harmony.statFileJson === 'function' &&
    typeof harmony.readFileSliceBase64 === 'function'
  ) {
    const readSide = async (p: string): Promise<{ size: number; bytes: Uint8Array }> => {
      if (!p) return { size: 0, bytes: new Uint8Array() };
      if (!isNativeFsPath(p)) {
        const full = await readRawBytesWeb(p);
        return { size: full.length, bytes: full.subarray(offset, offset + pageSize) };
      }
      try {
        const [statJson, sliceB64] = await Promise.all([
          harmony.statFileJson!(p),
          harmony.readFileSliceBase64!(p, offset, pageSize),
        ]);
        const stat = JSON.parse(statJson) as { size?: number };
        return {
          size: Number(stat.size) || 0,
          bytes: sliceB64 ? base64ToBytes(sliceB64) : new Uint8Array(),
        };
      } catch (err) {
        throw friendlyReadError(err);
      }
    };
    const [l, r] = await Promise.all([readSide(leftPath), readSide(rightPath)]);
    return {
      offset,
      pageSize,
      leftSize: l.size,
      rightSize: r.size,
      leftBytes: Array.from(l.bytes),
      rightBytes: Array.from(r.bytes),
    };
  }
  const readFallbackSide = async (p: string): Promise<Uint8Array> => {
    if (!p) return new Uint8Array();
    return readRawBytesWeb(p);
  };
  const [lb, rb] = await Promise.all([readFallbackSide(leftPath), readFallbackSide(rightPath)]);
  return {
    offset,
    pageSize,
    leftSize: lb.length,
    rightSize: rb.length,
    leftBytes: Array.from(lb.subarray(offset, offset + pageSize)),
    rightBytes: Array.from(rb.subarray(offset, offset + pageSize)),
  };
}

export async function readHexSliceWeb(
  path: string,
  offset: number,
  len: number,
): Promise<{ size: number; bytes: number[] }> {
  if (!path) return { size: 0, bytes: [] };
  const h = getHarmonyBridge();
  if (
    h &&
    isNativeFsPath(path) &&
    typeof h.statFileJson === 'function' &&
    typeof h.readFileSliceBase64 === 'function'
  ) {
    try {
      const [statJson, sliceB64] = await Promise.all([
        h.statFileJson(path),
        h.readFileSliceBase64(path, offset, len),
      ]);
      const stat = JSON.parse(statJson) as { size?: number };
      return {
        size: Number(stat.size) || 0,
        bytes: sliceB64 ? Array.from(base64ToBytes(sliceB64)) : [],
      };
    } catch (err) {
      throw friendlyReadError(err);
    }
  }
  const src = await openByteSourceWeb(path);
  const chunk = await src.read(offset, len);
  return { size: src.size, bytes: Array.from(chunk) };
}

export async function findHexPatternWeb(
  path: string,
  pattern: number[],
  startOffset: number,
): Promise<number | null> {
  if (!pattern || pattern.length === 0) return null;
  const pat = pattern.map((b) => b & 0xff);
  const first = pat[0];
  const src = await openByteSourceWeb(path);
  const start = Math.max(0, Math.floor(startOffset) || 0);
  const overlap = pat.length - 1;
  for (let base = start; base + pat.length <= src.size; base += SLICE_CHUNK_BYTES) {
    // Read chunk plus (pattern.length - 1) overlap bytes so matches spanning chunk boundaries are found
    const bytes = await src.read(base, SLICE_CHUNK_BYTES + overlap);
    const lastStart = Math.min(SLICE_CHUNK_BYTES - 1, bytes.length - pat.length);
    let i = bytes.indexOf(first, 0);
    while (i >= 0 && i <= lastStart) {
      let ok = true;
      for (let j = 1; j < pat.length; j++) {
        if (bytes[i + j] !== pat[j]) {
          ok = false;
          break;
        }
      }
      if (ok) return base + i;
      i = bytes.indexOf(first, i + 1);
    }
    if (bytes.length < SLICE_CHUNK_BYTES + overlap) break;
  }
  return null;
}

function groupHexPatchRuns(patches: HexBytePatch[]): Array<{ offset: number; bytes: Uint8Array }> {
  const byOffset = new Map<number, number>();
  for (const p of patches) {
    const off = Math.floor(Number(p.offset));
    if (!Number.isFinite(off) || off < 0) continue;
    byOffset.set(off, p.value & 0xff); // last write wins
  }
  const offsets = Array.from(byOffset.keys()).sort((a, b) => a - b);
  const runs: Array<{ offset: number; bytes: Uint8Array }> = [];
  let i = 0;
  while (i < offsets.length) {
    let j = i;
    while (j + 1 < offsets.length && offsets[j + 1] === offsets[j] + 1) j++;
    const bytes = new Uint8Array(j - i + 1);
    for (let k = i; k <= j; k++) bytes[k - i] = byOffset.get(offsets[k])!;
    runs.push({ offset: offsets[i], bytes });
    i = j + 1;
  }
  return runs;
}

export async function patchHexFileWeb(path: string, patches: HexBytePatch[]): Promise<number> {
  if (path.startsWith('git::') || path.includes('!/')) {
    throw new Error('无法直接覆盖只读虚拟路径（Git 历史版本或压缩包条目） / Cannot overwrite a read-only item (Git history version or archive entry)');
  }
  const runs = groupHexPatchRuns(patches || []);
  const harmony = getHarmonyBridge();
  if (harmony && isNativeFsPath(path) && typeof harmony.patchFileBytes === 'function') {
    // In-place patch: never truncates or rewrites the whole file
    const st = await statFileWeb(path, true);
    const curSize = st ? st.size : 0;
    if (runs.length === 0) return curSize;
    const payload = runs.map((r) => ({ offset: r.offset, bytesBase64: bytesToBase64(r.bytes) }));
    const ok = await harmony.patchFileBytes(path, JSON.stringify(payload));
    if (!ok) {
      throw new Error('保存失败，文件未被修改 / Save failed — the file was not changed');
    }
    const last = runs[runs.length - 1];
    return Math.max(curSize, last.offset + last.bytes.length);
  }
  // Fallback: full read → modify → full write. Never write if the original could not be read completely.
  let orig: Uint8Array;
  try {
    orig = await readRawBytesWeb(path);
  } catch (err) {
    const base = friendlyReadError(err).message;
    throw new Error(`无法读取原文件，已取消保存以免损坏文件 / Cannot read the original file — save cancelled to protect it（${base}）`);
  }
  const st = await statFileWeb(path);
  if (st && st.size !== orig.length) {
    throw new Error('原文件读取不完整，已取消保存以免损坏文件 / The original file was not read completely — save cancelled to protect it');
  }
  if (runs.length === 0) return orig.length;
  const last = runs[runs.length - 1];
  const maxEnd = Math.max(orig.length, last.offset + last.bytes.length);
  const next = new Uint8Array(maxEnd);
  next.set(orig, 0);
  for (const r of runs) next.set(r.bytes, r.offset);
  await writeRawBytesWeb(path, next);
  return next.length;
}

// ---------- Picture Compare Engine (Canvas 2D Pixel Diff) ----------

function loadImg(url: string, label = ''): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => {
      const suffix = label ? ` (${label})` : '';
      reject(
        new Error(
          trWeb(
            `图片解码失败${suffix}：文件可能已损坏或格式不受支持`,
            `Failed to decode image${suffix}: file may be corrupted or an unsupported format`,
          ),
        ),
      );
    };
    img.src = url;
  });
}

function inspectImagePixelProps(
  format: string,
  rawBytes: Uint8Array | null,
  pixels: ImageData,
): { colorType: string; bitsPerPixel: number; hasAlpha: boolean } {
  const fmt = format.toUpperCase();
  if (fmt === 'JPEG' || fmt === 'JPG' || fmt === 'BMP') {
    return { colorType: 'Rgb8', bitsPerPixel: 24, hasAlpha: false };
  }
  // Scan rendered alpha channel for actual transparency
  let hasTransparentPixel = false;
  const data = pixels.data;
  for (let i = 3; i < data.length; i += 4) {
    if (data[i] < 255) {
      hasTransparentPixel = true;
      break;
    }
  }
  if (
    fmt === 'PNG' &&
    rawBytes &&
    rawBytes.length >= 26 &&
    rawBytes[0] === 0x89 &&
    rawBytes[1] === 0x50 &&
    rawBytes[2] === 0x4e &&
    rawBytes[3] === 0x47 &&
    rawBytes[12] === 0x49 &&
    rawBytes[13] === 0x48 &&
    rawBytes[14] === 0x44 &&
    rawBytes[15] === 0x52
  ) {
    const bitDepth = rawBytes[24] || 8;
    const pngColorType = rawBytes[25];
    if (pngColorType === 0) {
      return {
        colorType: bitDepth === 16 ? 'L16' : 'L8',
        bitsPerPixel: hasTransparentPixel ? 32 : bitDepth,
        hasAlpha: hasTransparentPixel,
      };
    }
    if (pngColorType === 2) {
      return {
        colorType: hasTransparentPixel ? 'Rgba8' : bitDepth === 16 ? 'Rgb16' : 'Rgb8',
        bitsPerPixel: hasTransparentPixel ? bitDepth * 4 : bitDepth * 3,
        hasAlpha: hasTransparentPixel,
      };
    }
    if (pngColorType === 4) {
      return {
        colorType: bitDepth === 16 ? 'La16' : 'La8',
        bitsPerPixel: bitDepth * 2,
        hasAlpha: true,
      };
    }
    if (pngColorType === 6) {
      return {
        colorType: bitDepth === 16 ? 'Rgba16' : 'Rgba8',
        bitsPerPixel: bitDepth * 4,
        hasAlpha: true,
      };
    }
  }
  return {
    colorType: hasTransparentPixel ? 'Rgba8' : 'Rgb8',
    bitsPerPixel: hasTransparentPixel ? 32 : 24,
    hasAlpha: hasTransparentPixel,
  };
}

interface LoadedImageInfo {
  path: string;
  url: string;
  size: number;
  format: string;
  sha256: string;
  img: HTMLImageElement;
  pixels: ImageData;
  colorType: string;
  bitsPerPixel: number;
  hasAlpha: boolean;
}

async function loadImageForCompareWeb(
  p: string,
  side: 'left' | 'right',
): Promise<LoadedImageInfo> {
  let url: string;
  let size: number;
  let format: string;
  let sha256: string;
  let rawBytes: Uint8Array | null = null;

  if (p.startsWith('demo://images/')) {
    url = makeDemoImageDataUrl(p.includes('before') || side === 'left' ? 'left' : 'right');
    const b64Part = url.split(',')[1] || '';
    rawBytes = base64ToBytes(b64Part);
    size = rawBytes.length;
    format = 'PNG';
    sha256 = await sha256BytesWeb(rawBytes);
  } else if (p.startsWith('data:image/')) {
    const m = /^data:image\/([a-z0-9+.-]+);base64,/i.exec(p);
    const b64Part = p.split(',')[1] || '';
    rawBytes = base64ToBytes(b64Part);
    url = p;
    size = rawBytes.length;
    format = (m?.[1] || 'PNG').toUpperCase();
    sha256 = await sha256BytesWeb(rawBytes);
  } else {
    await assertFullReadableWeb(p);
    rawBytes = await readRawBytesWeb(p);
    const sniffed = sniffImageFormatAndMime(p, rawBytes);
    format = sniffed.format;
    sha256 = await sha256BytesWeb(rawBytes);
    url = `data:${sniffed.mime};base64,${bytesToBase64(rawBytes)}`;
    size = rawBytes.length;
  }

  const label = p.startsWith('data:') ? side : p.split(/[\\/]/).pop() || p;
  const img = await loadImg(url, label);
  const w = img.naturalWidth;
  const h = img.naturalHeight;
  const MAX_IMAGE_COMPARE_PIXELS = 64_000_000;
  if (!(w > 0 && h > 0)) {
    throw new Error(
      trWeb(
        `图片尺寸无效（${w} × ${h}）：${label}`,
        `Invalid image dimensions (${w} × ${h}) for ${label}`,
      ),
    );
  }
  if (w * h > MAX_IMAGE_COMPARE_PIXELS) {
    throw new Error(
      trWeb(
        `图片分辨率过高（${w} × ${h}，超过 6400 万像素安全上限）：${label}`,
        `Image resolution too large (${w} × ${h}, exceeds 64 MP safety limit) for ${label}`,
      ),
    );
  }
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  const ctx = c.getContext('2d');
  if (!ctx) {
    throw new Error(
      trWeb(
        '无法初始化 2D 画布上下文以进行图片对比',
        'Failed to initialize 2D canvas context for image comparison',
      ),
    );
  }
  ctx.drawImage(img, 0, 0);
  const pixels = ctx.getImageData(0, 0, w, h);
  const props = inspectImagePixelProps(format, rawBytes, pixels);
  return {
    path: p,
    url,
    size,
    format,
    sha256,
    img,
    pixels,
    colorType: props.colorType,
    bitsPerPixel: props.bitsPerPixel,
    hasAlpha: props.hasAlpha,
  };
}

function sniffImageFormatAndMime(path: string, bytes: Uint8Array): { format: string; mime: string } {
  if (bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    return { format: 'PNG', mime: 'image/png' };
  }
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return { format: 'JPEG', mime: 'image/jpeg' };
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x46 &&
    bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50
  ) {
    return { format: 'WEBP', mime: 'image/webp' };
  }
  if (bytes.length >= 6 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) {
    return { format: 'GIF', mime: 'image/gif' };
  }
  if (bytes.length >= 2 && bytes[0] === 0x42 && bytes[1] === 0x4d) {
    return { format: 'BMP', mime: 'image/bmp' };
  }
  if (bytes.length >= 4 && bytes[0] === 0x00 && bytes[1] === 0x00 && bytes[2] === 0x01 && bytes[3] === 0x00) {
    return { format: 'ICO', mime: 'image/x-icon' };
  }
  const ext = (path.split('.').pop() || 'png').toLowerCase();
  if (ext === 'jpg' || ext === 'jpeg') return { format: 'JPEG', mime: 'image/jpeg' };
  if (ext === 'webp') return { format: 'WEBP', mime: 'image/webp' };
  if (ext === 'gif') return { format: 'GIF', mime: 'image/gif' };
  if (ext === 'bmp') return { format: 'BMP', mime: 'image/bmp' };
  if (ext === 'ico') return { format: 'ICO', mime: 'image/x-icon' };
  if (ext === 'svg') return { format: 'SVG', mime: 'image/svg+xml' };
  if (ext === 'avif') return { format: 'AVIF', mime: 'image/avif' };
  return { format: 'PNG', mime: 'image/png' };
}

export async function compareImagesWeb(
  leftPath: string,
  rightPath: string,
  tolerance: number,
  ignoreAlpha: boolean,
): Promise<ImageCompareResult> {
  const [lInfo, rInfo] = await Promise.all([
    loadImageForCompareWeb(leftPath, 'left'),
    loadImageForCompareWeb(rightPath, 'right'),
  ]);
  const lImg = lInfo.img;
  const rImg = rInfo.img;
  const lData = lInfo.pixels;
  const rData = rInfo.pixels;

  const outW = Math.max(lImg.naturalWidth, rImg.naturalWidth, 1);
  const outH = Math.max(lImg.naturalHeight, rImg.naturalHeight, 1);
  if (outW * outH > 64_000_000) {
    throw new Error(
      trWeb(
        `组合画布分辨率过高（${outW} × ${outH}，超过 6400 万像素安全上限）`,
        `Combined diff canvas too large (${outW} × ${outH}, exceeds 64 MP safety limit)`,
      ),
    );
  }

  const diffCanvas = document.createElement('canvas');
  diffCanvas.width = outW;
  diffCanvas.height = outH;
  const dCtx = diffCanvas.getContext('2d');
  if (!dCtx) {
    throw new Error(
      trWeb(
        '无法初始化 2D 画布上下文以生成差异图',
        'Failed to initialize 2D canvas context for diff image rendering',
      ),
    );
  }
  const out = dCtx.createImageData(outW, outH);

  let mismatched = 0;
  let maxDelta = 0;
  let minX = outW;
  let minY = outH;
  let maxX = -1;
  let maxY = -1;

  for (let y = 0; y < outH; y++) {
    for (let x = 0; x < outW; x++) {
      const di = (y * outW + x) * 4;
      const inL = x < lImg.naturalWidth && y < lImg.naturalHeight;
      const inR = x < rImg.naturalWidth && y < rImg.naturalHeight;
      if (inL && inR) {
        const li = (y * lImg.naturalWidth + x) * 4;
        const ri = (y * rImg.naturalWidth + x) * 4;
        const dr = Math.abs(lData.data[li] - rData.data[ri]);
        const dg = Math.abs(lData.data[li + 1] - rData.data[ri + 1]);
        const db = Math.abs(lData.data[li + 2] - rData.data[ri + 2]);
        const da = ignoreAlpha ? 0 : Math.abs(lData.data[li + 3] - rData.data[ri + 3]);
        const delta = Math.max(dr, dg, db, da);
        if (delta > maxDelta) maxDelta = delta;
        if (delta > tolerance) {
          mismatched++;
          if (x < minX) minX = x;
          if (y < minY) minY = y;
          if (x > maxX) maxX = x;
          if (y > maxY) maxY = y;
          out.data[di] = Math.min(255, 160 + Math.round((delta * 95) / 255));
          out.data[di + 1] = 36;
          out.data[di + 2] = 56;
          out.data[di + 3] = 255;
        } else {
          const lum = (lData.data[li] * 77 + lData.data[li + 1] * 150 + lData.data[li + 2] * 29) >> 8;
          const m = Math.min(255, Math.floor(lum / 2) + 24);
          out.data[di] = m;
          out.data[di + 1] = m;
          out.data[di + 2] = m;
          out.data[di + 3] = 255;
        }
      } else if (!inL && !inR) {
        out.data[di] = 0;
        out.data[di + 1] = 0;
        out.data[di + 2] = 0;
        out.data[di + 3] = 0;
      } else {
        mismatched++;
        maxDelta = 255;
        if (x < minX) minX = x;
        if (y < minY) minY = y;
        if (x > maxX) maxX = x;
        if (y > maxY) maxY = y;
        out.data[di] = 56;
        out.data[di + 1] = 189;
        out.data[di + 2] = 248;
        out.data[di + 3] = 255;
      }
    }
  }
  dCtx.putImageData(out, 0, 0);

  const totalPixels = outW * outH;
  const sameDimensions = lImg.naturalWidth === rImg.naturalWidth && lImg.naturalHeight === rImg.naturalHeight;
  const diffBbox: DiffBoundingBox | null =
    mismatched > 0 && maxX >= minX && maxY >= minY
      ? { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1, pixelCount: mismatched }
      : null;
  return {
    left: {
      path: leftPath,
      width: lImg.naturalWidth,
      height: lImg.naturalHeight,
      format: lInfo.format,
      colorType: lInfo.colorType,
      fileSize: lInfo.size,
      sha256: lInfo.sha256,
      dataUrl: lInfo.url,
    },
    right: {
      path: rightPath,
      width: rImg.naturalWidth,
      height: rImg.naturalHeight,
      format: rInfo.format,
      colorType: rInfo.colorType,
      fileSize: rInfo.size,
      sha256: rInfo.sha256,
      dataUrl: rInfo.url,
    },
    diffDataUrl: diffCanvas.toDataURL('image/png'),
    stats: {
      totalPixels,
      mismatchedPixels: mismatched,
      mismatchPercent: totalPixels === 0 ? 0 : (mismatched / totalPixels) * 100,
      maxChannelDelta: maxDelta,
      identical: sameDimensions && mismatched === 0,
      sameDimensions,
      diffBbox,
    },
  };
}

export async function compareImageMetadataWeb(
  leftPath: string,
  rightPath: string,
): Promise<ImageMetadataCompare> {
  const [lInfo, rInfo] = await Promise.all([
    loadImageForCompareWeb(leftPath, 'left'),
    loadImageForCompareWeb(rightPath, 'right'),
  ]);
  const toMeta = (m: LoadedImageInfo): ImageMetadataDto => ({
    path: m.path,
    format: m.format,
    width: m.img.naturalWidth,
    height: m.img.naturalHeight,
    colorType: m.colorType,
    bitsPerPixel: m.bitsPerPixel,
    hasAlpha: m.hasAlpha,
    fileSize: m.size,
    sha256: m.sha256,
    exif: [],
  });
  const left = toMeta(lInfo);
  const right = toMeta(rInfo);
  const yesNo = (v: boolean) => (v ? trWeb('是', 'Yes') : trWeb('否', 'No'));
  const specs: Array<[string, string, string, string]> = [
    ['format', trWeb('格式', 'Format'), left.format, right.format],
    ['dimensions', trWeb('尺寸', 'Dimensions'), `${left.width} × ${left.height}`, `${right.width} × ${right.height}`],
    ['colorType', trWeb('色彩类型', 'Color Type'), left.colorType, right.colorType],
    ['bitsPerPixel', trWeb('色深 (位/像素)', 'Bits/Pixel'), String(left.bitsPerPixel), String(right.bitsPerPixel)],
    ['hasAlpha', trWeb('Alpha 通道', 'Alpha Channel'), yesNo(left.hasAlpha), yesNo(right.hasAlpha)],
    ['fileSize', trWeb('文件大小', 'File Size'), String(left.fileSize), String(right.fileSize)],
  ];
  const rows: MetadataRow[] = specs.map(([key, label, lv, rv]) => ({
    key,
    group: 'basic',
    label,
    left: lv,
    right: rv,
    differs: lv !== rv,
  }));
  return {
    left,
    right,
    rows,
    differingRows: rows.filter((r) => r.differs).length,
  };
}

// ---------- Storage & Report Helpers ----------

const WEB_STORE_KEY = 'cleardiff_store_v1';

const DEFAULT_WEB_PREFERENCES = {
  locale: 'zh-CN' as const,
  theme: 'light' as const,
  fontSize: 13,
  tabSize: 4,
  showLineNumbers: true,
  showWhitespace: false,
  wordWrap: false,
  confirmBeforeDelete: true,
  timestampToleranceSecs: 2,
  editorFontFamily: '',
  checkUpdates: true,
  autoRefresh: true,
  viewDefaults: {} as Record<string, Record<string, unknown>>,
  skippedUpdateVersion: '',
  permanentDelete: false,
};

export function loadStoreWeb(): SessionStoreData {
  const harmony = getHarmonyBridge();
  const raw = harmony ? harmony.readStorage() : localStorage.getItem(WEB_STORE_KEY) || '';
  if (raw) {
    try {
      const parsed = JSON.parse(raw) as Partial<SessionStoreData>;
      return {
        sessions: Array.isArray(parsed.sessions) ? parsed.sessions : [],
        recents: Array.isArray(parsed.recents) ? parsed.recents : [],
        preferences: { ...DEFAULT_WEB_PREFERENCES, ...(parsed.preferences ?? {}) },
        folderFilterPresets: Array.isArray(parsed.folderFilterPresets) ? parsed.folderFilterPresets : [],
      };
    } catch {
      // ignore corrupted
    }
  }
  return {
    sessions: [],
    recents: [],
    preferences: { ...DEFAULT_WEB_PREFERENCES },
    folderFilterPresets: [],
  };
}

export function saveStoreWeb(store: SessionStoreData): void {
  const json = JSON.stringify(store, null, 2);
  const harmony = getHarmonyBridge();
  if (harmony) {
    harmony.writeStorage(json);
  } else {
    localStorage.setItem(WEB_STORE_KEY, json);
  }
}

export function exportUnifiedPatchWeb(
  leftLabel: string,
  rightLabel: string,
  left: string,
  right: string,
  contextRadius = 3,
): string {
  const diff = diffTextsWeb(left, right, {
    ignoreCase: false, whitespace: 'exact', ignoreBlankLines: false, ignoreLineEndings: true,
    ignoreComments: false, unimportantRegexes: [], algorithm: 'myers', computeInline: false,
  });
  const rows = diff.rows;
  const ctx = Math.max(0, Math.floor(contextRadius));
  const out = [`--- ${leftLabel}`, `+++ ${rightLabel}`];

  // Merge hunks whose context windows overlap
  const ranges: Array<{ start: number; end: number }> = [];
  for (const h of diff.hunks) {
    const s = Math.max(0, h.startRow - ctx);
    const e = Math.min(rows.length - 1, h.endRow + ctx);
    if (ranges.length > 0 && s <= ranges[ranges.length - 1].end + 1) {
      ranges[ranges.length - 1].end = Math.max(ranges[ranges.length - 1].end, e);
    } else {
      ranges.push({ start: s, end: e });
    }
  }

  for (const rng of ranges) {
    const body: string[] = [];
    let oldStart = 0;
    let newStart = 0;
    let oldCount = 0;
    let newCount = 0;
    let i = rng.start;

    while (i <= rng.end) {
      const r = rows[i];
      if (!r) { i++; continue; }
      if (r.kind === 'equal' || r.kind === 'unimportant') {
        if (oldStart === 0 && r.leftLineNo != null) oldStart = r.leftLineNo;
        if (newStart === 0 && r.rightLineNo != null) newStart = r.rightLineNo;
        body.push(` ${r.leftText ?? ''}`);
        oldCount++;
        newCount++;
        i++;
      } else {
        // Group all deletions before all additions for this contiguous change block
        const dels: string[] = [];
        const adds: string[] = [];
        while (i <= rng.end && rows[i] && rows[i].kind !== 'equal' && rows[i].kind !== 'unimportant') {
          const cur = rows[i];
          if (cur.leftText != null && (cur.kind === 'leftOnly' || cur.kind === 'changed')) {
            if (oldStart === 0 && cur.leftLineNo != null) oldStart = cur.leftLineNo;
            dels.push(`-${cur.leftText}`);
            oldCount++;
          }
          if (cur.rightText != null && (cur.kind === 'rightOnly' || cur.kind === 'changed')) {
            if (newStart === 0 && cur.rightLineNo != null) newStart = cur.rightLineNo;
            adds.push(`+${cur.rightText}`);
            newCount++;
          }
          i++;
        }
        body.push(...dels, ...adds);
      }
    }
    if (oldCount === 0 && oldStart === 0) oldStart = 0;
    if (newCount === 0 && newStart === 0) newStart = 0;
    out.push(`@@ -${oldStart},${oldCount} +${newStart},${newCount} @@`);
    out.push(...body);
  }
  return out.join('\n') + '\n';
}

export function exportTextHtmlWeb(
  title: string,
  leftLabel: string,
  rightLabel: string,
  diff: TextDiffResult,
): string {
  const esc = (s: string) =>
    s
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const renderCell = (text: string | null | undefined, spans: InlineSpan[] | null | undefined): string => {
    if (spans && spans.length > 0) {
      return spans
        .map((sp) => (sp.changed ? `<mark>${esc(sp.text)}</mark>` : esc(sp.text)))
        .join('');
    }
    return esc(text ?? '');
  };
  const s = diff.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>总行数：<strong>${s.totalRows}</strong></span><span>相同：<strong>${s.sameLines}</strong></span><span>变更：<strong>${s.changedLines}</strong></span><span>仅左侧：<strong>${s.leftOnlyLines}</strong></span><span>仅右侧：<strong>${s.rightOnlyLines}</strong></span><span>差异块：<strong>${s.totalHunks}</strong></span></div>`,
    `<div class="summary"><span>Total Rows: <strong>${s.totalRows}</strong></span><span>Same: <strong>${s.sameLines}</strong></span><span>Changed: <strong>${s.changedLines}</strong></span><span>Left Only: <strong>${s.leftOnlyLines}</strong></span><span>Right Only: <strong>${s.rightOnlyLines}</strong></span><span>Hunks: <strong>${s.totalHunks}</strong></span></div>`,
  );
  const rowsHtml = diff.rows
    .map((r) => {
      const lc = r.kind === 'changed' || r.kind === 'leftOnly' ? 'del' : r.kind === 'rightOnly' ? 'empty' : '';
      const rc = r.kind === 'changed' || r.kind === 'rightOnly' ? 'add' : r.kind === 'leftOnly' ? 'empty' : '';
      return `<tr><td class="ln">${r.leftLineNo ?? ''}</td><td class="${lc}"><pre>${renderCell(r.leftText, r.leftSpans)}</pre></td><td class="ln">${r.rightLineNo ?? ''}</td><td class="${rc}"><pre>${renderCell(r.rightText, r.rightSpans)}</pre></td></tr>`;
    })
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(title)}</title><style>body{margin:0;background:#f7f9fc;color:#1e2430;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}header{padding:14px 16px;background:#eef2f7;border-bottom:1px solid #dfe4ee}h2{margin:0 0 8px 0;font-size:17px}.summary{display:flex;flex-wrap:wrap;gap:14px;font-size:12.5px;color:#475569}table{width:100%;border-collapse:collapse;background:#fff;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px}th{background:#f1f5f9;border-bottom:1px solid #dfe4ee;padding:6px 8px;text-align:left;font-weight:600}td{border-bottom:1px solid #e5e9f0;padding:2px 6px;vertical-align:top}pre{margin:0;white-space:pre-wrap;word-break:break-word}.ln{width:48px;text-align:right;color:#64748b;background:#f8fafc;user-select:none}.del{background:#ffeff1}.add{background:#eafaf1}.empty{background:#f8fafc}mark{background:rgba(245,158,11,.32);color:inherit;border-radius:2px}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#dfe1e5}header{background:#23262e;border-bottom-color:#323642}.summary{color:#94a3b8}table{background:#1e1f22}th{background:#262933;border-bottom-color:#323642;color:#f1f5f9}td{border-bottom-color:#2c2e33}.ln{color:#6f737a;background:#24262b}.del{background:rgba(239,68,68,.18)}.add{background:rgba(16,185,129,.18)}.empty{background:#23252a}mark{background:rgba(250,204,21,.28)}}@media print{body{background:#fff;color:#000}header{background:#fff;border-bottom:1px solid #ccc}table{background:#fff}th{background:#f3f4f6}.ln{background:#f9fafb;color:#555}.del{background:#fee2e2}.add{background:#dcfce7}}</style></head><body><header><h2>${esc(title)}</h2>${summaryHtml}</header><table><thead><tr><th class="ln">#</th><th>${esc(leftLabel)}</th><th class="ln">#</th><th>${esc(rightLabel)}</th></tr></thead><tbody>${rowsHtml}</tbody></table></body></html>`;
}

export function detectSessionKindWeb(leftPath: string, rightPath: string, basePath?: string): SessionKind {
  if (basePath) return 'textMerge';
  if (documentKindFromPath(leftPath) || documentKindFromPath(rightPath)) return 'textCompare';
  const ext = ((leftPath || rightPath).split('.').pop() || '').toLowerCase();
  if (['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico', 'avif'].includes(ext)) return 'pictureCompare';
  if (['csv', 'tsv', 'xlsx', 'xlsm', 'xls'].includes(ext)) return 'tableCompare';
  if (isZipArchivePath(leftPath) || isZipArchivePath(rightPath)) return 'folderCompare';
  if (['bin', 'exe', 'dll', 'so', 'dylib', 'wasm', 'dat'].includes(ext)) return 'hexCompare';
  if (!ext || leftPath.endsWith('/') || rightPath.endsWith('/')) return 'folderCompare';
  return 'textCompare';
}

export async function downloadOrSaveReportWeb(
  filename: string,
  content: string,
  mime = 'text/html',
): Promise<string | null> {
  const harmony = getHarmonyBridge();
  if (harmony) {
    try {
      const saved = await harmony.saveFile(filename, bytesToBase64(encUtf8(content)), mime);
      return saved && saved.trim() ? saved.trim() : null;
    } catch (err) {
      if (isHarmonyCancelError(err)) return null;
      throw err;
    }
  }
  triggerBrowserBlobDownload(filename, encUtf8(content), `${mime};charset=utf-8`);
  return filename;
}

// ---------- Structured Text Transform & Folder CSV / Duplicate Finder (Web / HarmonyOS) ----------

function sortJsonKeysDeep(val: unknown, depth = 0): unknown {
  if (depth > 128) {
    throw new Error('JSON 嵌套层级过深（上限 128） / JSON nesting too deep (limit 128)');
  }
  if (Array.isArray(val)) return val.map((item) => sortJsonKeysDeep(item, depth + 1));
  if (val && typeof val === 'object') {
    const out: Record<string, unknown> = {};
    for (const k of Object.keys(val as Record<string, unknown>).sort()) {
      Object.defineProperty(out, k, {
        value: sortJsonKeysDeep((val as Record<string, unknown>)[k], depth + 1),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  }
  return val;
}

export function formatStructuredTextWeb(text: string, kind: string, sortKeys = false): string {
  const normalizedKind = kind.trim().toLowerCase();
  if (normalizedKind === 'json' || normalizedKind === 'json-sort') {
    const parsed: unknown = JSON.parse(text);
    const target = sortKeys || normalizedKind === 'json-sort' ? sortJsonKeysDeep(parsed) : parsed;
    return `${JSON.stringify(target, null, 2)}\n`;
  }
  if (normalizedKind === 'xml') {
    const compact = text.replace(/>\s+</g, '><').trim();
    const tokens = compact.replace(/(>)(<)(\/*)/g, '$1\n$2$3').split('\n');
    let indent = 0;
    const formatted: string[] = [];
    for (const raw of tokens) {
      const line = raw.trim();
      if (!line) continue;
      if (/^<\//.test(line)) indent = Math.max(0, indent - 1);
      formatted.push(`${'  '.repeat(indent)}${line}`);
      if (/^<[^!?/][^>]*[^/]>$/.test(line) && !/<\/[^>]+>$/.test(line)) indent++;
    }
    return `${formatted.join('\n')}\n`;
  }
  if (normalizedKind.startsWith('lines-sort')) {
    const ci = normalizedKind.includes('ci');
    const dedup = normalizedKind.includes('unique');
    const lines = text.replace(/\r\n/g, '\n').split('\n');
    lines.sort((a, b) => (ci ? a.toLowerCase().localeCompare(b.toLowerCase()) : a.localeCompare(b)));
    if (!dedup) return lines.join('\n');
    const seen = new Set<string>();
    return lines
      .filter((l) => {
        const key = ci ? l.toLowerCase() : l;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      })
      .join('\n');
  }
  if (normalizedKind === 'trim-trailing') {
    return text
      .replace(/\r\n/g, '\n')
      .split('\n')
      .map((l) => l.replace(/[ \t]+$/, ''))
      .join('\n');
  }
  return text;
}

export function exportFolderDiffCsvWeb(result: FolderCompareResult): string {
  const esc = (raw: string) => {
    const trimmed = raw.trimStart();
    const v = /^[=+\-@\t\r\n]/.test(trimmed) || /^[\t\r\n]/.test(raw) ? `'${raw}` : raw;
    return /[",\r\n]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
  };
  const lines: string[] = [
    'Relative Path,Type,Status,Left Size,Left Modified,Right Size,Right Modified,Detail',
  ];
  for (const e of result.entries) {
    const entryType = e.isDir ? 'dir' : e.isArchive ? 'archive' : 'file';
    lines.push(
      [
        esc(e.relPath),
        entryType,
        e.status,
        e.left && !e.isDir ? String(e.left.size) : '',
        e.left && !e.isDir ? new Date(e.left.modifiedMs).toISOString() : '',
        e.right && !e.isDir ? String(e.right.size) : '',
        e.right && !e.isDir ? new Date(e.right.modifiedMs).toISOString() : '',
        esc(e.detail ?? ''),
      ].join(','),
    );
  }
  return `\uFEFF${lines.join('\n')}\n`;
}

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

/**
 * Incremental FIPS 180-4 SHA-256 hasher so files larger than 64 MB can be hashed
 * chunk-by-chunk via `readFileSliceBase64` without loading the entire file into RAM.
 */
export class StreamingSha256 {
  private h0 = 0x6a09e667;
  private h1 = 0xbb67ae85;
  private h2 = 0x3c6ef372;
  private h3 = 0xa54ff53a;
  private h4 = 0x510e527f;
  private h5 = 0x9b05688c;
  private h6 = 0x1f83d9ab;
  private h7 = 0x5be0cd19;
  private readonly block = new Uint8Array(64);
  private readonly w = new Uint32Array(64);
  private blockLen = 0;
  private totalBytes = 0;

  update(data: Uint8Array): void {
    const len = data.length;
    if (len === 0) return;
    this.totalBytes += len;
    let offset = 0;
    if (this.blockLen > 0) {
      const take = Math.min(64 - this.blockLen, len);
      this.block.set(data.subarray(0, take), this.blockLen);
      this.blockLen += take;
      offset += take;
      if (this.blockLen === 64) {
        this.compress(this.block, 0);
        this.blockLen = 0;
      }
    }
    while (offset + 64 <= len) {
      this.compress(data, offset);
      offset += 64;
    }
    if (offset < len) {
      this.block.set(data.subarray(offset), 0);
      this.blockLen = len - offset;
    }
  }

  private compress(buf: Uint8Array, off: number): void {
    const w = this.w;
    for (let i = 0; i < 16; i++) {
      const p = off + i * 4;
      w[i] = ((buf[p] << 24) | (buf[p + 1] << 16) | (buf[p + 2] << 8) | buf[p + 3]) >>> 0;
    }
    for (let i = 16; i < 64; i++) {
      const v15 = w[i - 15];
      const s0 = ((v15 >>> 7) | (v15 << 25)) ^ ((v15 >>> 18) | (v15 << 14)) ^ (v15 >>> 3);
      const v2 = w[i - 2];
      const s1 = ((v2 >>> 17) | (v2 << 15)) ^ ((v2 >>> 19) | (v2 << 13)) ^ (v2 >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = this.h0;
    let b = this.h1;
    let c = this.h2;
    let d = this.h3;
    let e = this.h4;
    let f = this.h5;
    let g = this.h6;
    let h = this.h7;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + t1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) >>> 0;
    }
    this.h0 = (this.h0 + a) >>> 0;
    this.h1 = (this.h1 + b) >>> 0;
    this.h2 = (this.h2 + c) >>> 0;
    this.h3 = (this.h3 + d) >>> 0;
    this.h4 = (this.h4 + e) >>> 0;
    this.h5 = (this.h5 + f) >>> 0;
    this.h6 = (this.h6 + g) >>> 0;
    this.h7 = (this.h7 + h) >>> 0;
  }

  digestHex(): string {
    const pad = new Uint8Array(this.blockLen < 56 ? 64 : 128);
    pad.set(this.block.subarray(0, this.blockLen), 0);
    pad[this.blockLen] = 0x80;
    const bitLenOffset = pad.length - 8;
    const hi = Math.floor(this.totalBytes / 0x20000000) >>> 0;
    const lo = ((this.totalBytes & 0x1fffffff) * 8) >>> 0;
    pad[bitLenOffset] = (hi >>> 24) & 0xff;
    pad[bitLenOffset + 1] = (hi >>> 16) & 0xff;
    pad[bitLenOffset + 2] = (hi >>> 8) & 0xff;
    pad[bitLenOffset + 3] = hi & 0xff;
    pad[bitLenOffset + 4] = (lo >>> 24) & 0xff;
    pad[bitLenOffset + 5] = (lo >>> 16) & 0xff;
    pad[bitLenOffset + 6] = (lo >>> 8) & 0xff;
    pad[bitLenOffset + 7] = lo & 0xff;

    this.compress(pad, 0);
    if (pad.length === 128) this.compress(pad, 64);

    const words = [this.h0, this.h1, this.h2, this.h3, this.h4, this.h5, this.h6, this.h7];
    return words.map((x) => x.toString(16).padStart(8, '0')).join('');
  }
}

async function sha256BytesWeb(bytes: Uint8Array): Promise<string> {
  if (typeof crypto !== 'undefined' && crypto.subtle) {
    const copy = new Uint8Array(bytes.byteLength);
    copy.set(bytes);
    const digest = await crypto.subtle.digest('SHA-256', copy.buffer);
    return Array.from(new Uint8Array(digest))
      .map((b) => b.toString(16).padStart(2, '0'))
      .join('');
  }
  const hasher = new StreamingSha256();
  hasher.update(bytes);
  return hasher.digestHex();
}

const FINGERPRINT_SLICE_BYTES = 8192;
const FINGERPRINT_THRESHOLD_BYTES = 64 * 1024;

/** Fast 24 KB head + mid + tail pre-filter hash for large files. */
async function quickFingerprintFileWeb(
  path: string,
  size: number,
  signal?: AbortSignal,
): Promise<string> {
  if (signal?.aborted) throw createAbortError();
  const src = await openByteSourceWeb(path, true);
  const effectiveSize = src.size || size;
  const sampleLen = Math.min(FINGERPRINT_SLICE_BYTES, effectiveSize);
  const midOff = Math.max(0, Math.floor((effectiveSize - sampleLen) / 2));
  const tailOff = Math.max(0, effectiveSize - sampleLen);
  const [head, mid, tail] = await Promise.all([
    src.read(0, sampleLen),
    src.read(midOff, sampleLen),
    src.read(tailOff, sampleLen),
  ]);
  const combined = new Uint8Array(head.length + mid.length + tail.length);
  combined.set(head, 0);
  combined.set(mid, head.length);
  combined.set(tail, head.length + mid.length);
  return `${effectiveSize}:${await sha256BytesWeb(combined)}`;
}

/**
 * Computes full SHA-256 for any file size, using streaming 2 MB slice reads for
 * files exceeding `LARGE_FILE_THRESHOLD_BYTES` (including >64 MB files on HarmonyOS PC).
 */
async function hashFileStreamingWeb(
  path: string,
  size: number,
  signal?: AbortSignal,
): Promise<string> {
  if (signal?.aborted) throw createAbortError();
  if (size <= LARGE_FILE_THRESHOLD_BYTES && !canSliceReadWeb(path)) {
    const bytes = await readRawBytesWeb(path);
    return sha256BytesWeb(bytes);
  }
  if (size <= LARGE_FILE_THRESHOLD_BYTES) {
    const bytes = await readRawBytesWeb(path);
    return sha256BytesWeb(bytes);
  }
  const src = await openByteSourceWeb(path, true);
  const hasher = new StreamingSha256();
  for (let off = 0; off < src.size; off += SLICE_CHUNK_BYTES) {
    if (signal?.aborted) throw createAbortError();
    const chunk = await src.read(off, SLICE_CHUNK_BYTES);
    if (chunk.length === 0) break;
    hasher.update(chunk);
  }
  return hasher.digestHex();
}

const RENAME_TEXT_SIMILARITY_MAX_BYTES = 256 * 1024;
const RENAME_TEXT_SIMILARITY_MAX_CANDIDATES = 64;
const RENAME_TEXT_SIMILARITY_THRESHOLD = 0.7;

function buildLineMultiset(text: string): { counts: Map<string, number>; total: number } {
  const counts = new Map<string, number>();
  let total = 0;
  for (const raw of text.split('\n')) {
    const line = raw.trim();
    if (!line) continue;
    counts.set(line, (counts.get(line) ?? 0) + 1);
    total++;
  }
  return { counts, total };
}

function lineMultisetSimilarity(
  a: { counts: Map<string, number>; total: number },
  b: { counts: Map<string, number>; total: number },
): number {
  if (a.total === 0 || b.total === 0) return 0;
  const [small, large] = a.counts.size <= b.counts.size ? [a.counts, b.counts] : [b.counts, a.counts];
  let common = 0;
  for (const [k, ca] of small.entries()) {
    const cb = large.get(k);
    if (cb) common += Math.min(ca, cb);
  }
  return (2 * common) / (a.total + b.total);
}

/**
 * Pairs `leftOrphan` and `rightOrphan` files with matching size & SHA-256 hash
 * (plus high-similarity small text files) into `status: 'renamed'` linked rows.
 */
async function detectRenamesWeb(
  entries: FolderEntryNode[],
  signal?: AbortSignal,
): Promise<number> {
  const leftBySize = new Map<number, number[]>();
  const rightBySize = new Map<number, number[]>();
  const leftOrphans: number[] = [];
  const rightOrphans: number[] = [];

  for (let i = 0; i < entries.length; i++) {
    const e = entries[i];
    if (e.isDir) continue;
    if (e.status === 'leftOrphan' && e.left) {
      leftOrphans.push(i);
      const list = leftBySize.get(e.left.size);
      if (list) list.push(i);
      else leftBySize.set(e.left.size, [i]);
    } else if (e.status === 'rightOrphan' && e.right) {
      rightOrphans.push(i);
      const list = rightBySize.get(e.right.size);
      if (list) list.push(i);
      else rightBySize.set(e.right.size, [i]);
    }
  }
  if (leftOrphans.length === 0 || rightOrphans.length === 0) return 0;

  const matchedLeft = new Set<number>();
  const matchedRight = new Set<number>();
  let totalPairs = 0;

  const linkPair = (li: number, ri: number, similarityPct?: number) => {
    const lNode = entries[li];
    const rNode = entries[ri];
    lNode.status = 'renamed';
    lNode.pairedRelPath = rNode.relPath;
    rNode.status = 'renamed';
    rNode.pairedRelPath = lNode.relPath;
    if (similarityPct != null && similarityPct < 100) {
      lNode.contentDiff = true;
      rNode.contentDiff = true;
      lNode.detail = trWeb(
        `重命名/移动 (相似 ${similarityPct}%) → ${rNode.relPath}`,
        `Renamed/Moved (${similarityPct}% similar) → ${rNode.relPath}`,
      );
      rNode.detail = trWeb(
        `重命名/移动 (相似 ${similarityPct}%) ← ${lNode.relPath}`,
        `Renamed/Moved (${similarityPct}% similar) ← ${lNode.relPath}`,
      );
    } else {
      lNode.contentDiff = false;
      rNode.contentDiff = false;
      lNode.detail = trWeb(`重命名/移动 → ${rNode.relPath}`, `Renamed/Moved → ${rNode.relPath}`);
      rNode.detail = trWeb(`重命名/移动 ← ${lNode.relPath}`, `Renamed/Moved ← ${lNode.relPath}`);
    }
    matchedLeft.add(li);
    matchedRight.add(ri);
    totalPairs++;
  };

  // Stage 1: Exact matching size + SHA-256 content hash
  for (const [size, lIndices] of leftBySize.entries()) {
    const rIndices = rightBySize.get(size);
    if (!rIndices || rIndices.length === 0) continue;
    if (signal?.aborted) throw createAbortError();

    let lSurviving = lIndices;
    let rSurviving = rIndices;

    // Fast pre-filter for large files before full hashing
    if (size > FINGERPRINT_THRESHOLD_BYTES) {
      const lFp = new Map<string, number[]>();
      const rFpSet = new Set<string>();
      const rFp = new Map<string, number[]>();
      for (const ri of rIndices) {
        try {
          const fp = await quickFingerprintFileWeb(entries[ri].right!.fullPath, size, signal);
          rFpSet.add(fp);
          const arr = rFp.get(fp);
          if (arr) arr.push(ri);
          else rFp.set(fp, [ri]);
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
        }
      }
      const nextL: number[] = [];
      const matchedFps = new Set<string>();
      for (const li of lIndices) {
        try {
          const fp = await quickFingerprintFileWeb(entries[li].left!.fullPath, size, signal);
          if (rFpSet.has(fp)) {
            matchedFps.add(fp);
            nextL.push(li);
            const arr = lFp.get(fp);
            if (arr) arr.push(li);
            else lFp.set(fp, [li]);
          }
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
        }
      }
      const nextR: number[] = [];
      for (const fp of matchedFps) {
        const arr = rFp.get(fp);
        if (arr) nextR.push(...arr);
      }
      lSurviving = nextL;
      rSurviving = nextR;
      if (lSurviving.length === 0 || rSurviving.length === 0) continue;
    }

    const leftBuckets = new Map<string, number[]>();
    const rightBuckets = new Map<string, number[]>();
    for (const li of lSurviving) {
      try {
        const hash =
          size === 0 ? '0' : await hashFileStreamingWeb(entries[li].left!.fullPath, size, signal);
        const arr = leftBuckets.get(hash);
        if (arr) arr.push(li);
        else leftBuckets.set(hash, [li]);
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }
    for (const ri of rSurviving) {
      try {
        const hash =
          size === 0 ? '0' : await hashFileStreamingWeb(entries[ri].right!.fullPath, size, signal);
        const arr = rightBuckets.get(hash);
        if (arr) arr.push(ri);
        else rightBuckets.set(hash, [ri]);
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }

    for (const [hash, lList] of leftBuckets.entries()) {
      const rList = rightBuckets.get(hash);
      if (!rList || rList.length === 0) continue;
      lList.sort((a, b) => entries[a].relPath.localeCompare(entries[b].relPath));
      rList.sort((a, b) => entries[a].relPath.localeCompare(entries[b].relPath));
      const rUsed = new Uint8Array(rList.length);
      const lUnmatched: number[] = [];

      // Pass 1: prefer identical filename (pure directory move) in O(K) via name->positions map
      const rByName = new Map<string, number[]>();
      for (let idx = 0; idx < rList.length; idx++) {
        const nm = entries[rList[idx]].name;
        const arr = rByName.get(nm);
        if (arr) arr.push(idx);
        else rByName.set(nm, [idx]);
      }
      const rNameCursor = new Map<string, number>();
      for (const li of lList) {
        const name = entries[li].name;
        const bucket = rByName.get(name);
        const cur = rNameCursor.get(name) ?? 0;
        if (bucket && cur < bucket.length) {
          const pos = bucket[cur];
          rNameCursor.set(name, cur + 1);
          rUsed[pos] = 1;
          linkPair(li, rList[pos]);
        } else {
          lUnmatched.push(li);
        }
      }
      // Pass 2: deterministic pairing for non-empty renamed files
      if (size > 0) {
        const rRem = rList.filter((_, idx) => !rUsed[idx]);
        const count = Math.min(lUnmatched.length, rRem.length);
        for (let k = 0; k < count; k++) {
          linkPair(lUnmatched[k], rRem[k]);
        }
      }
    }
  }

  // Stage 2: High-similarity text pairing for remaining small text orphans (renamed + edited)
  const remLeft = leftOrphans
    .filter(
      (idx) =>
        !matchedLeft.has(idx) &&
        (entries[idx].left?.size ?? 0) > 0 &&
        (entries[idx].left?.size ?? 0) <= RENAME_TEXT_SIMILARITY_MAX_BYTES &&
        !documentKindFromPath(entries[idx].name),
    )
    .slice(0, RENAME_TEXT_SIMILARITY_MAX_CANDIDATES);
  const remRight = rightOrphans
    .filter(
      (idx) =>
        !matchedRight.has(idx) &&
        (entries[idx].right?.size ?? 0) > 0 &&
        (entries[idx].right?.size ?? 0) <= RENAME_TEXT_SIMILARITY_MAX_BYTES &&
        !documentKindFromPath(entries[idx].name),
    )
    .slice(0, RENAME_TEXT_SIMILARITY_MAX_CANDIDATES);

  if (remLeft.length > 0 && remRight.length > 0) {
    interface TextCand {
      idx: number;
      size: number;
      ext: string;
      lines: { counts: Map<string, number>; total: number };
    }
    const extOf = (name: string) => {
      const dot = name.lastIndexOf('.');
      return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
    };
    const loadTextCand = async (idx: number, side: 'left' | 'right'): Promise<TextCand | null> => {
      if (signal?.aborted) throw createAbortError();
      const meta = side === 'left' ? entries[idx].left : entries[idx].right;
      if (!meta) return null;
      try {
        const bytes = await readRawBytesWeb(meta.fullPath);
        if (isProbablyBinary(bytes)) return null;
        const decoded = decodeTextWithEncoding(bytes);
        const lines = buildLineMultiset(decoded.text);
        if (lines.total < 2) return null;
        return { idx, size: meta.size, ext: extOf(entries[idx].name), lines };
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        return null;
      }
    };

    const lCands: TextCand[] = [];
    for (const idx of remLeft) {
      const c = await loadTextCand(idx, 'left');
      if (c) lCands.push(c);
    }
    const rCands: TextCand[] = [];
    for (const idx of remRight) {
      const c = await loadTextCand(idx, 'right');
      if (c) rCands.push(c);
    }

    const scored: Array<{ li: number; ri: number; sim: number; sameName: number; sameExt: number }> = [];
    for (const lc of lCands) {
      for (const rc of rCands) {
        const maxSz = Math.max(lc.size, rc.size);
        const minSz = Math.min(lc.size, rc.size);
        if (minSz * 2 < maxSz) continue;
        const sim = lineMultisetSimilarity(lc.lines, rc.lines);
        if (sim >= RENAME_TEXT_SIMILARITY_THRESHOLD) {
          scored.push({
            li: lc.idx,
            ri: rc.idx,
            sim,
            sameName: entries[lc.idx].name === entries[rc.idx].name ? 1 : 0,
            sameExt: lc.ext && lc.ext === rc.ext ? 1 : 0,
          });
        }
      }
    }
    scored.sort(
      (a, b) =>
        b.sim - a.sim ||
        b.sameName - a.sameName ||
        b.sameExt - a.sameExt ||
        entries[a.li].relPath.localeCompare(entries[b.li].relPath),
    );
    for (const pair of scored) {
      if (matchedLeft.has(pair.li) || matchedRight.has(pair.ri)) continue;
      linkPair(pair.li, pair.ri, Math.min(99, Math.round(pair.sim * 100)));
    }
  }

  return totalPairs;
}

export async function findDuplicateFilesWeb(root: string, signal?: AbortSignal): Promise<DuplicateGroup[]> {
  const checkAbort = () => {
    if (signal?.aborted) {
      const err = new Error('Aborted');
      err.name = 'AbortError';
      throw err;
    }
  };
  checkAbort();
  const { entries: map } = await scanFolderWeb(root, signal);
  checkAbort();
  const bySize = new Map<number, WebFsItem[]>();
  for (const item of map.values()) {
    if (item.isDir || item.size === 0) continue;
    const list = bySize.get(item.size);
    if (list) list.push(item);
    else bySize.set(item.size, [item]);
  }
  const groups: DuplicateGroup[] = [];
  for (const [size, items] of bySize.entries()) {
    checkAbort();
    if (items.length < 2) continue;

    // Stage 1: For large files (>64 KB), pre-filter by 24 KB head+mid+tail fingerprint
    let candidates = items;
    if (size > FINGERPRINT_THRESHOLD_BYTES) {
      const byFp = new Map<string, WebFsItem[]>();
      for (const item of items) {
        checkAbort();
        try {
          const fp = await quickFingerprintFileWeb(item.fullPath, size);
          const arr = byFp.get(fp);
          if (arr) arr.push(item);
          else byFp.set(fp, [item]);
        } catch {
          // skip unreadable file
        }
      }
      candidates = [];
      for (const bucket of byFp.values()) {
        if (bucket.length >= 2) candidates.push(...bucket);
      }
      if (candidates.length < 2) continue;
    }

    // Stage 2: Full streaming SHA-256 (supports >64 MB files cleanly via readFileSliceBase64)
    const byHash = new Map<string, string[]>();
    for (const item of candidates) {
      checkAbort();
      try {
        const hash = await hashFileStreamingWeb(item.fullPath, size, signal);
        const arr = byHash.get(hash);
        if (arr) arr.push(item.fullPath);
        else byHash.set(hash, [item.fullPath]);
      } catch {
        // skip unreadable file
      }
    }
    for (const [sha256, paths] of byHash.entries()) {
      if (paths.length >= 2) {
        paths.sort();
        groups.push({ sha256, size, paths });
      }
    }
  }
  groups.sort((a, b) => {
    const wa = a.size * (a.paths.length - 1);
    const wb = b.size * (b.paths.length - 1);
    return wb - wa || b.size - a.size;
  });
  return groups;
}

// ---------- Built-in Git Demo Engine (HarmonyOS PC / Web Instant Preview) ----------

const DEMO_GIT_EMPTY_TREE_SHA = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';
const DEMO_GIT_MERGE_BASE_SHA = '7d21c034f8a12b6e9c0d1234567890abcdef0003';

const DEMO_GIT_COMMITS: GitCommitInfo[] = [
  {
    hash: 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01',
    shortHash: 'e8c41a2',
    author: 'FWPT Team',
    date: '2026-12-01 14:10',
    subject: 'feat: Git compare with Bezier ribbons and merge-base diff',
  },
  {
    hash: 'a4f90b17c2e83d4a6b9c1234567890abcdef0002',
    shortHash: 'a4f90b1',
    author: 'Alice Lin',
    date: '2026-11-30 22:40',
    subject: 'feat: upgrade folder compare with flatten view, quick search & CSV export',
  },
  {
    hash: '7d21c034f8a12b6e9c0d1234567890abcdef0003',
    shortHash: '7d21c03',
    author: 'FWPT Team',
    date: '2026-11-29 18:00',
    subject: 'chore: ClearDiff v1.0.0 initial release',
  },
];

const DEMO_GIT_STASHES: GitStashInfo[] = [
  {
    reference: 'stash@{0}',
    branch: 'feature/v1.0.1',
    subject: 'WIP on feature/v1.0.1: Bezier diff ribbons & default Light theme polish',
    date: '2026-12-01 14:15',
  },
];

const DEMO_GIT_CONFLICT_FILES: string[] = ['config/release.json'];

const DEMO_GIT_MAIN_FILES: Record<string, string> = {
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.0\nSupported views:\n- Folder Compare & Sync\n- Text Compare & 3-Way Merge\n- Table, Hex & Picture Compare\n`,
  'src/router.ts': `export type SessionRoute = 'home' | 'folder' | 'text' | 'merge';\n\nexport function normalizeRoute(input: string): SessionRoute {\n  if (input === 'folder' || input === 'text' || input === 'merge') {\n    return input;\n  }\n  return 'home';\n}\n`,
  'config/release.json': `{\n  "version": "1.0.0",\n  "channel": "stable",\n  "defaultTheme": "dark",\n  "features": {\n    "gitCompare": false,\n    "clipboardQuickCompare": false\n  }\n}\n`,
  'src/legacy_diff.ts': `// Deprecated line-only diff helper\nexport function legacyDiff(a: string, b: string): boolean {\n  return a === b;\n}\n`,
};

const DEMO_GIT_MID_FILES: Record<string, string> = {
  ...DEMO_GIT_MAIN_FILES,
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.1\nSupported views:\n- Folder Compare (Flatten / Sort / Quick Search / CSV)\n- Text Compare & 3-Way Merge\n- Table, Hex & Picture Compare\n`,
};

const DEMO_GIT_FEATURE_FILES: Record<string, string> = {
  'README.md': `# ClearDiff Demo Repository\n\nVersion: 1.0.2\nSupported views:\n- Folder Compare (Flatten / Sort / Quick Search / CSV)\n- Text Compare (Bezier Ribbons, Collapse Unchanged, Unified Mode) & 3-Way Merge\n- Table, Hex & Picture Compare\n- Advanced Git Compare (Tree, Blame, File History, Stashes, 3-Way Conflicts)\n`,
  'src/router.ts': `export type SessionRoute = 'home' | 'folder' | 'text' | 'merge' | 'git';\n\nexport function normalizeRoute(input: string): SessionRoute {\n  if (input === 'folder' || input === 'text' || input === 'merge' || input === 'git') {\n    return input;\n  }\n  return 'home';\n}\n`,
  'config/release.json': `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "duplicateFinder": true,\n    "ideaDiffRibbons": true\n  }\n}\n`,
  'src/git_compare.ts': `export interface GitDiffPreview {\n  leftRef: string;\n  rightRef: string;\n  filesChanged: number;\n  blameEnabled: boolean;\n}\n\nexport function formatRefPair(leftRef: string, rightRef: string): string {\n  return \`\${leftRef}..\${rightRef}\`;\n}\n`,
};

const DEMO_GIT_STASH0_FILES: Record<string, string> = {
  ...DEMO_GIT_FEATURE_FILES,
  'src/git_compare.ts': `export interface GitDiffPreview {\n  leftRef: string;\n  rightRef: string;\n  filesChanged: number;\n  blameEnabled: boolean;\n  collapseUnchanged: boolean;\n}\n\nexport function formatRefPair(leftRef: string, rightRef: string): string {\n  return \`\${leftRef} ⇄ \${rightRef}\`;\n}\n`,
};

const DEMO_GIT_INDEX_FILES: Record<string, string> = {
  ...DEMO_GIT_FEATURE_FILES,
  'config/release.json': `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "duplicateFinder": true,\n    "ideaDiffRibbons": true,\n    "splitDropZone": true\n  }\n}\n`,
};

const DEMO_GIT_WORKING_TREE: Record<string, string> = {
  ...DEMO_GIT_INDEX_FILES,
  'README.md': `${DEMO_GIT_FEATURE_FILES['README.md']}\n> Working tree preview: unstaged documentation edit ready for inline editing & Ctrl+S save.\n`,
};

const DEMO_GIT_MAIN_TIP_FILES: Record<string, string> = {
  ...DEMO_GIT_MAIN_FILES,
  'CHANGELOG.md': `# Changelog\n\n## 1.0.0-hotfix (main)\n- Maintenance patch landed on main after branching feature/v1.0.1\n`,
};

function getDemoGitSnapshot(gitRef: string): Record<string, string> {
  const ref = gitRef.trim();
  if (ref === DEMO_GIT_EMPTY_TREE_SHA) return {};
  if (ref === 'WORKING_TREE') return DEMO_GIT_WORKING_TREE;
  if (ref === 'INDEX') return DEMO_GIT_INDEX_FILES;
  if (ref === 'stash@{0}') return DEMO_GIT_STASH0_FILES;
  if (ref === 'main' || ref === 'origin/main') {
    return DEMO_GIT_MAIN_TIP_FILES;
  }
  if (
    ref === 'v1.0.0' ||
    ref === '7d21c03' ||
    ref === '7d21c034f8a12b6e9c0d1234567890abcdef0003' ||
    ref === 'a4f90b1^' ||
    ref === 'a4f90b1~1' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002^' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002~1'
  ) {
    return DEMO_GIT_MAIN_FILES;
  }
  if (
    ref === 'HEAD~1' ||
    ref === 'HEAD^' ||
    ref === 'a4f90b1' ||
    ref === 'a4f90b17c2e83d4a6b9c1234567890abcdef0002' ||
    ref === 'e8c41a2^' ||
    ref === 'e8c41a2~1' ||
    ref === 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01^' ||
    ref === 'e8c41a29b4d10f7c5a3e8b1234567890abcdef01~1'
  ) {
    return DEMO_GIT_MID_FILES;
  }
  if (ref.endsWith('^') || ref.endsWith('~1')) {
    return DEMO_GIT_EMPTY_TREE_SHA === ref ? {} : DEMO_GIT_MAIN_FILES;
  }
  return DEMO_GIT_FEATURE_FILES;
}

export function inspectGitRepoWeb(path: string): GitRepoInfo {
  const repoRoot = path.trim() || 'demo://git/cleardiff-demo';
  const isDirty =
    JSON.stringify(DEMO_GIT_WORKING_TREE) !== JSON.stringify(DEMO_GIT_FEATURE_FILES);
  return {
    repoRoot,
    currentBranch: 'feature/v1.0.1',
    headShortSha: 'e8c41a2',
    isDirty,
    localBranches: ['feature/v1.0.1', 'main'],
    remoteBranches: ['origin/main'],
    tags: ['v1.0.0', 'v1.0.2'],
    commits: DEMO_GIT_COMMITS,
    stashes: DEMO_GIT_STASHES,
    conflictFiles: [...DEMO_GIT_CONFLICT_FILES],
  };
}

export function compareGitRefsWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): GitCompareResult {
  const lSnap = getDemoGitSnapshot(leftRef);
  const rSnap = getDemoGitSnapshot(rightRef);
  const allPaths = Array.from(new Set([...Object.keys(lSnap), ...Object.keys(rSnap)])).sort();

  const files: GitChangedFile[] = [];
  const stats: GitCompareStats = {
    totalFiles: 0,
    added: 0,
    modified: 0,
    deleted: 0,
    renamed: 0,
    typeChanged: 0,
    totalAdditions: 0,
    totalDeletions: 0,
  };

  const diffOpts: TextDiffOptions = {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: false,
  };

  for (const p of allPaths) {
    const lContent = lSnap[p];
    const rContent = rSnap[p];
    if (lContent === rContent) continue;

    if (lContent === undefined && rContent !== undefined) {
      const adds = rContent === '' ? 0 : rContent.replace(/\n$/, '').split('\n').length;
      files.push({ path: p, oldPath: null, status: 'added', additions: adds, deletions: 0, isBinary: false });
      stats.added++;
      stats.totalAdditions += adds;
    } else if (lContent !== undefined && rContent === undefined) {
      const dels = lContent === '' ? 0 : lContent.replace(/\n$/, '').split('\n').length;
      files.push({ path: p, oldPath: null, status: 'deleted', additions: 0, deletions: dels, isBinary: false });
      stats.deleted++;
      stats.totalDeletions += dels;
    } else {
      const d = diffTextsWeb(lContent, rContent, diffOpts);
      const adds = d.stats.changedLines + d.stats.rightOnlyLines;
      const dels = d.stats.changedLines + d.stats.leftOnlyLines;
      files.push({ path: p, oldPath: null, status: 'modified', additions: adds, deletions: dels, isBinary: false });
      stats.modified++;
      stats.totalAdditions += adds;
      stats.totalDeletions += dels;
    }
  }
  stats.totalFiles = files.length;

  const isVirtual = (r: string) => r === 'WORKING_TREE' || r === 'INDEX';
  const commits =
    !isVirtual(leftRef) && !isVirtual(rightRef) && leftRef !== rightRef
      ? DEMO_GIT_COMMITS.slice(0, leftRef === 'HEAD~1' ? 1 : 2)
      : [];

  return {
    repoRoot: repoRoot.trim() || 'demo://git/cleardiff-demo',
    leftRef,
    rightRef,
    files,
    commits,
    stats,
  };
}

export function compareGitCommitWeb(repoRoot: string, commitHash: string): GitCompareResult {
  const cleanHash = commitHash.trim();
  const matched =
    DEMO_GIT_COMMITS.find((c) => c.hash === cleanHash || c.shortHash === cleanHash || c.hash.startsWith(cleanHash)) ??
    DEMO_GIT_COMMITS[0];
  const isRoot = matched.shortHash === '7d21c03';
  const leftRef = isRoot ? DEMO_GIT_EMPTY_TREE_SHA : `${matched.hash}^`;
  const rightRef = matched.hash;
  const res = compareGitRefsWeb(repoRoot, leftRef, rightRef);
  return {
    ...res,
    leftRef,
    rightRef,
    commits: [matched],
  };
}

export function getGitFileHistoryWeb(
  _repoRoot: string,
  relPath: string,
  maxCount = 30,
): GitCommitInfo[] {
  const clean = relPath.trim().replace(/^\/+/, '');
  if (!clean || maxCount === 0) return [];
  const snapshots: Array<{ commit: GitCommitInfo; cur: Record<string, string>; prev: Record<string, string> }> = [
    { commit: DEMO_GIT_COMMITS[0], cur: DEMO_GIT_FEATURE_FILES, prev: DEMO_GIT_MID_FILES },
    { commit: DEMO_GIT_COMMITS[1], cur: DEMO_GIT_MID_FILES, prev: DEMO_GIT_MAIN_FILES },
    { commit: DEMO_GIT_COMMITS[2], cur: DEMO_GIT_MAIN_FILES, prev: {} },
  ];
  const matched: GitCommitInfo[] = [];
  for (const item of snapshots) {
    if (item.cur[clean] !== item.prev[clean]) {
      matched.push(item.commit);
    }
  }
  return (matched.length > 0 ? matched : DEMO_GIT_COMMITS.slice(0, 1)).slice(0, maxCount);
}

export function getGitFileBlameWeb(
  _repoRoot: string,
  gitRef: string,
  relPath: string,
): GitBlameLine[] {
  const ref = gitRef.trim();
  if (ref === DEMO_GIT_EMPTY_TREE_SHA) return [];
  const snap = getDemoGitSnapshot(ref);
  const content = snap[relPath];
  if (!content) return [];

  const mainLines = new Set((DEMO_GIT_MAIN_FILES[relPath] ?? '').split('\n'));
  const midLines = new Set((DEMO_GIT_MID_FILES[relPath] ?? '').split('\n'));
  const featLines = new Set((DEMO_GIT_FEATURE_FILES[relPath] ?? '').split('\n'));
  const rawLines = content.endsWith('\n') ? content.slice(0, -1).split('\n') : content.split('\n');

  return rawLines.map((line, idx) => {
    let commit: GitCommitInfo | null = null;
    if ((ref === 'WORKING_TREE' || ref === 'INDEX') && !featLines.has(line)) {
      return {
        lineNo: idx + 1,
        hash: '0000000000000000000000000000000000000000',
        shortHash: '0000000',
        author: 'Not Committed Yet',
        date: '2026-12-01 14:18',
        summary: ref === 'INDEX' ? 'Staged local change' : 'Working tree local edit',
      };
    }
    if (mainLines.has(line)) {
      commit = DEMO_GIT_COMMITS[2];
    } else if (midLines.has(line)) {
      commit = DEMO_GIT_COMMITS[1];
    } else {
      commit = DEMO_GIT_COMMITS[0];
    }
    return {
      lineNo: idx + 1,
      hash: commit.hash,
      shortHash: commit.shortHash,
      author: commit.author,
      date: commit.date,
      summary: commit.subject,
    };
  });
}

export function readGitConflictStagesWeb(repoRoot: string, relPath: string): GitConflictStages {
  const root = repoRoot.trim() || 'demo://git/cleardiff-demo';
  const cleanRel = relPath.trim().replace(/^\/+/, '');
  const workingPath = `${root.replace(/\/+$/, '')}/${cleanRel}`;
  if (cleanRel === 'config/release.json') {
    return {
      relPath: cleanRel,
      workingPath,
      baseContent: DEMO_GIT_MAIN_FILES['config/release.json'],
      oursContent: `{\n  "version": "1.0.2",\n  "channel": "stable",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "clipboardQuickCompare": true,\n    "ideaDiffRibbons": true\n  }\n}\n`,
      theirsContent: `{\n  "version": "1.0.2",\n  "channel": "enterprise",\n  "defaultTheme": "light",\n  "features": {\n    "gitCompare": true,\n    "duplicateFinder": true,\n    "splitDropZone": true\n  }\n}\n`,
    };
  }
  return {
    relPath: cleanRel,
    workingPath,
    baseContent: DEMO_GIT_MAIN_FILES[cleanRel] ?? '',
    oursContent: DEMO_GIT_FEATURE_FILES[cleanRel] ?? DEMO_GIT_WORKING_TREE[cleanRel] ?? '',
    theirsContent: DEMO_GIT_STASH0_FILES[cleanRel] ?? DEMO_GIT_MID_FILES[cleanRel] ?? '',
  };
}

export function readGitFileContentWeb(
  repoRoot: string,
  gitRef: string,
  relPath: string,
): TextFileDocument {
  const snap = getDemoGitSnapshot(gitRef);
  const content = snap[relPath] ?? '';
  const bytes = encUtf8(content);
  return {
    path: `git::${repoRoot}::${gitRef}::${relPath}`,
    fileName: relPath.split('/').pop() || relPath,
    content,
    encoding: 'UTF-8',
    hasBom: false,
    lineEnding: 'LF',
    byteSize: bytes.length,
    lineCount: content === '' ? 0 : content.split('\n').length,
    language: detectLanguage(relPath),
    isBinary: false,
    readOnly: gitRef !== 'WORKING_TREE',
    modifiedMs: Date.now(),
  };
}

export function checkoutGitFileWeb(_repoRoot: string, sourceRef: string, relPath: string): void {
  if (sourceRef === 'WORKING_TREE') {
    throw new Error('不能从工作区自身检出文件 / Cannot check out a file from the working tree itself');
  }
  const snap = getDemoGitSnapshot(sourceRef);
  if (relPath in snap) {
    DEMO_GIT_WORKING_TREE[relPath] = snap[relPath];
  } else {
    delete DEMO_GIT_WORKING_TREE[relPath];
  }
}

export function exportGitDiffPatchWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): string {
  const res = compareGitRefsWeb(repoRoot, leftRef, rightRef);
  const lSnap = getDemoGitSnapshot(leftRef);
  const rSnap = getDemoGitSnapshot(rightRef);
  return res.files
    .map((f) =>
      exportUnifiedPatchWeb(
        `a/${f.oldPath || f.path}`,
        `b/${f.path}`,
        lSnap[f.oldPath || f.path] ?? '',
        rSnap[f.path] ?? '',
      ),
    )
    .join('\n');
}

export function exportGitDiffHtmlWeb(repoRoot: string, result: GitCompareResult): string {
  const esc = (s: string) =>
    s
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  const lang = htmlLangTag();
  const docTitle = t('reportGitTitle');
  const heading = t('reportGitHeading');
  const colStatus = t('reportColStatus');
  const colPath = t('reportColPath');
  const statusMap: Record<string, string> = {
    added: trWeb('新增', 'Added'),
    modified: trWeb('修改', 'Modified'),
    deleted: trWeb('删除', 'Deleted'),
    renamed: trWeb('重命名', 'Renamed'),
    typeChanged: trWeb('类型变更', 'Type Changed'),
  };
  const s = result.stats;
  const summaryHtml = trWeb(
    `<div class="summary"><span>变更文件：<strong>${s.totalFiles}</strong></span><span>新增：<strong>${s.added}</strong></span><span>修改：<strong>${s.modified}</strong></span><span>删除：<strong>${s.deleted}</strong></span><span>重命名：<strong>${s.renamed}</strong></span><span class="add">+${s.totalAdditions}</span><span class="del">-${s.totalDeletions}</span></div>`,
    `<div class="summary"><span>Files: <strong>${s.totalFiles}</strong></span><span>Added: <strong>${s.added}</strong></span><span>Modified: <strong>${s.modified}</strong></span><span>Deleted: <strong>${s.deleted}</strong></span><span>Renamed: <strong>${s.renamed}</strong></span><span class="add">+${s.totalAdditions}</span><span class="del">-${s.totalDeletions}</span></div>`,
  );
  const rows = result.files
    .map(
      (f) =>
        `<tr><td><span class="badge ${esc(f.status)}">${esc(statusMap[f.status] ?? f.status)}</span></td><td>${esc(f.oldPath ? `${f.oldPath} → ${f.path}` : f.path)}</td><td class="add">+${f.additions}</td><td class="del">-${f.deletions}</td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}"><head><meta charset="UTF-8"><title>${esc(docTitle)}</title><style>body{background:#f7f9fc;color:#1e2430;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;margin:0}header{padding:14px 16px;background:#eef2f7;border-bottom:1px solid #dfe4ee}h2{margin:0 0 8px 0;font-size:17px}.summary{display:flex;flex-wrap:wrap;gap:14px;font-size:12.5px;color:#475569}table{width:100%;border-collapse:collapse;background:#fff;font-size:13px}th,td{padding:7px 12px;border-bottom:1px solid #e5e9f0;text-align:left}th{background:#f1f5f9}.add{color:#15803d;font-weight:600}.del{color:#dc2626;font-weight:600}.badge{display:inline-block;padding:1px 7px;border-radius:10px;font-size:11.5px;background:#e2e8f0;color:#334155}.badge.added{background:#dcfce7;color:#166534}.badge.modified{background:#dbeafe;color:#1e40af}.badge.deleted{background:#fee2e2;color:#991b1b}.badge.renamed{background:#f3e8ff;color:#6b21a8}@media (prefers-color-scheme:dark){body{background:#181a1f;color:#dfe1e5}header{background:#23262e;border-bottom-color:#323642}.summary{color:#94a3b8}table{background:#1e1f22}th{background:#262933;color:#f1f5f9}th,td{border-bottom-color:#323438}.add{color:#34d399}.del{color:#f87171}.badge{background:#2e323d;color:#cbd5e1}.badge.added{background:rgba(16,185,129,.22);color:#6ee7b7}.badge.modified{background:rgba(59,130,246,.22);color:#93c5fd}.badge.deleted{background:rgba(239,68,68,.22);color:#fca5a5}.badge.renamed{background:rgba(168,85,247,.22);color:#d8b4fe}}@media print{body{background:#fff;color:#000}header{background:#fff;border-bottom:1px solid #ccc}table{background:#fff}th{background:#f3f4f6}}</style></head><body><header><h2>${esc(heading)}: ${esc(repoRoot)} (${esc(result.leftRef)} ⇄ ${esc(result.rightRef)})</h2>${summaryHtml}</header><table><thead><tr><th>${esc(colStatus)}</th><th>${esc(colPath)}</th><th>+</th><th>-</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
}

export function configureGitExternalToolWeb(exePath?: string | null): string {
  const exe = (exePath?.trim() || 'cleardiff').replace(/\\/g, '/').replace(/'/g, `'\\''`);
  return [
    'git config --global diff.tool cleardiff',
    `git config --global difftool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\""`,
    'git config --global difftool.prompt false',
    'git config --global merge.tool cleardiff',
    `git config --global mergetool.cleardiff.cmd "'${exe}' \\"$LOCAL\\" \\"$REMOTE\\" \\"$BASE\\" \\"$MERGED\\""`,
    'git config --global mergetool.cleardiff.trustExitCode false',
  ].join('\n');
}

export function findGitMergeBaseWeb(
  _repoRoot: string,
  leftRef: string,
  rightRef: string,
): string {
  if (leftRef.trim() === rightRef.trim()) return leftRef.trim();
  return DEMO_GIT_MERGE_BASE_SHA;
}

export function compareGitRefsMergeBaseWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): GitCompareResult {
  const base = findGitMergeBaseWeb(repoRoot, leftRef, rightRef);
  const res = compareGitRefsWeb(repoRoot, base, rightRef);
  return {
    ...res,
    leftRef: base,
    mergeBase: base,
    requestedLeftRef: leftRef,
  };
}

export function searchGitCommitsWeb(
  _repoRoot: string,
  query: string,
  _allRefs = false,
  maxCount = 80,
): GitCommitInfo[] {
  const q = query.trim().toLowerCase();
  if (!q) return DEMO_GIT_COMMITS.slice(0, maxCount);
  return DEMO_GIT_COMMITS.filter(
    (c) =>
      c.hash.toLowerCase().includes(q) ||
      c.shortHash.toLowerCase().includes(q) ||
      c.subject.toLowerCase().includes(q) ||
      c.author.toLowerCase().includes(q),
  ).slice(0, maxCount);
}

export function getGitStatusEntriesWeb(_repoRoot: string): GitStatusEntry[] {
  const keys = new Set<string>([
    ...Object.keys(DEMO_GIT_FEATURE_FILES),
    ...Object.keys(DEMO_GIT_INDEX_FILES),
    ...Object.keys(DEMO_GIT_WORKING_TREE),
    ...DEMO_GIT_CONFLICT_FILES,
  ]);
  const entries: GitStatusEntry[] = [];
  for (const rel of Array.from(keys).sort()) {
    const inHead = rel in DEMO_GIT_FEATURE_FILES;
    const inIdx = rel in DEMO_GIT_INDEX_FILES;
    const inWt = rel in DEMO_GIT_WORKING_TREE;
    const headTxt = DEMO_GIT_FEATURE_FILES[rel];
    const idxTxt = DEMO_GIT_INDEX_FILES[rel];
    const wtTxt = DEMO_GIT_WORKING_TREE[rel];
    const isConflicted = DEMO_GIT_CONFLICT_FILES.includes(rel);

    const indexStatus = !inHead && inIdx ? 'A' : inHead && !inIdx ? 'D' : headTxt !== idxTxt ? 'M' : ' ';
    const worktreeStatus = !inIdx && inWt ? '?' : inIdx && !inWt ? 'D' : idxTxt !== wtTxt ? 'M' : ' ';
    const isUntracked = !inHead && !inIdx && inWt;
    const isStaged = indexStatus !== ' ';
    const hasUnstaged = worktreeStatus !== ' ';
    if (!isStaged && !hasUnstaged && !isConflicted) continue;
    entries.push({
      path: rel,
      oldPath: null,
      indexStatus: isConflicted ? 'U' : indexStatus,
      worktreeStatus: isConflicted ? 'U' : worktreeStatus,
      isStaged,
      hasUnstaged,
      isUntracked,
      isConflicted,
    });
  }
  return entries;
}

function assertSafeDemoRelPath(relPath: string): string {
  const norm = relPath.replace(/\\/g, '/');
  if (
    !norm ||
    norm.startsWith('/') ||
    /^[A-Za-z]:/.test(norm) ||
    norm.split('/').some((s) => s === '..' || s === '.' || s.toLowerCase() === '.git' || s === '')
  ) {
    throw new Error(`无效相对路径 / Invalid relative path: ${relPath}`);
  }
  return norm;
}

export function stageGitFileWeb(_repoRoot: string, relPath: string): void {
  const norm = assertSafeDemoRelPath(relPath);
  if (norm in DEMO_GIT_WORKING_TREE) {
    DEMO_GIT_INDEX_FILES[norm] = DEMO_GIT_WORKING_TREE[norm];
  } else {
    delete DEMO_GIT_INDEX_FILES[norm];
  }
}

export function unstageGitFileWeb(_repoRoot: string, relPath: string): void {
  const norm = assertSafeDemoRelPath(relPath);
  if (norm in DEMO_GIT_FEATURE_FILES) {
    DEMO_GIT_INDEX_FILES[norm] = DEMO_GIT_FEATURE_FILES[norm];
  } else {
    delete DEMO_GIT_INDEX_FILES[norm];
  }
}
