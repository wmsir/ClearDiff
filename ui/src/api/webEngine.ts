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
import { activeLocale } from '../i18n';
import { annotateMovedBlocks } from '../utils/movedBlocks';
import { documentKindFromPath, extractDocumentFromBytes } from '../utils/documentText';
import {
  extractZipEntry,
  isXlsxPath,
  isZipArchivePath,
  parseXlsxSheet,
  parseZipIndex,
  type ZipArchiveIndex,
} from './zipXlsxWeb';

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
  let bin = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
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
    const saved = await harmony.saveFile(
      path.split(/[\\/]/).pop() || 'cleardiff.txt',
      b64,
      'application/octet-stream',
    );
    if (!saved || !saved.trim()) {
      throw new Error('保存已取消，原文件未被修改 / Save cancelled — file was not written');
    }
    return saved.trim();
  }
  DEMO_FILES.set(path, bytes);
  DEMO_MTIMES.set(path, Date.now());
  return path;
}

export function detectLanguage(path: string): string {
  const ext = (path.split('.').pop() || '').toLowerCase();
  const map: Record<string, string> = {
    rs: 'rust', ts: 'typescript', tsx: 'tsx', js: 'javascript', jsx: 'jsx',
    vue: 'html', html: 'html', css: 'css', json: 'json', xml: 'xml',
    yml: 'yaml', yaml: 'yaml', toml: 'toml', py: 'python', java: 'java',
    go: 'go', c: 'cpp', cpp: 'cpp', h: 'cpp', sql: 'sql', md: 'markdown',
    sh: 'shell', ini: 'ini',
  };
  return map[ext] || 'plaintext';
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

function decodeTextWithEncoding(
  bytes: Uint8Array,
  encodingOverride?: string | null,
): { text: string; encoding: string; hasBom: boolean; lineEnding: string } {
  let hasBom = false;
  let encoding = 'UTF-8';
  let slice = bytes;

  if (encodingOverride && encodingOverride.trim()) {
    const raw = encodingOverride.trim();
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

  let label = 'utf-8';
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    hasBom = true;
    encoding = 'UTF-8 BOM';
    slice = bytes.subarray(3);
  } else if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    hasBom = true;
    encoding = 'UTF-16 LE';
    label = 'utf-16le';
    slice = bytes.subarray(2);
  } else if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    hasBom = true;
    encoding = 'UTF-16 BE';
    label = 'utf-16be';
    slice = bytes.subarray(2);
  }
  const decoded = new TextDecoder(label, { fatal: false }).decode(slice);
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
  if (documentKindFromPath(fileName)) {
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
        extractionNote: '',
      };
    }
  }
  const decoded = decodeTextWithEncoding(bytes, encodingOverride);
  const content = decoded.text;
  const lines = content === '' ? 0 : content.split('\n').length;
  return {
    path,
    fileName: path.split(/[\\/]/).pop() || path,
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
  if (path.startsWith('git::') || path.includes('!/')) {
    throw new Error('无法直接覆盖只读虚拟路径（Git 历史版本或压缩包条目） / Cannot overwrite a read-only item (Git history version or archive entry)');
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

// ---------- Text Diff Engine (LCS + Inline Diff) ----------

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

function lcsDiffOps(a: string[], b: string[]): { ops: DiffOp[]; approximate: boolean } {
  // Trim common prefix & suffix for O(1) speedup on mostly identical files
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }

  const ops: DiffOp[] = [];
  let approximate = false;
  if (start > 0) ops.push({ type: 'equal', a0: 0, a1: start, b0: 0, b1: start });

  const midA = a.slice(start, endA);
  const midB = b.slice(start, endB);

  if (midA.length === 0 && midB.length > 0) {
    ops.push({ type: 'insert', a0: start, a1: start, b0: start, b1: endB });
  } else if (midB.length === 0 && midA.length > 0) {
    ops.push({ type: 'delete', a0: start, a1: endA, b0: start, b1: start });
  } else if (midA.length > 0 && midB.length > 0) {
    const n = midA.length;
    const m = midB.length;
    if (n * m <= 2_500_000) {
      const dp = new Int32Array((n + 1) * (m + 1));
      const stride = m + 1;
      for (let i = n - 1; i >= 0; i--) {
        for (let j = m - 1; j >= 0; j--) {
          if (midA[i] === midB[j]) dp[i * stride + j] = dp[(i + 1) * stride + (j + 1)] + 1;
          else dp[i * stride + j] = Math.max(dp[(i + 1) * stride + j], dp[i * stride + (j + 1)]);
        }
      }
      let i = 0;
      let j = 0;
      const raw: Array<{ eq: boolean; ai: number; bi: number }> = [];
      while (i < n && j < m) {
        if (midA[i] === midB[j]) {
          raw.push({ eq: true, ai: start + i, bi: start + j });
          i++;
          j++;
        } else if (dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
          i++;
        } else {
          j++;
        }
      }
      let curA = start;
      let curB = start;
      for (const anchor of raw) {
        if (anchor.ai > curA || anchor.bi > curB) {
          ops.push({
            type: anchor.ai > curA && anchor.bi > curB ? 'replace' : anchor.ai > curA ? 'delete' : 'insert',
            a0: curA,
            a1: anchor.ai,
            b0: curB,
            b1: anchor.bi,
          });
        }
        const prev = ops[ops.length - 1];
        if (prev && prev.type === 'equal' && prev.a1 === anchor.ai && prev.b1 === anchor.bi) {
          prev.a1++;
          prev.b1++;
        } else {
          ops.push({ type: 'equal', a0: anchor.ai, a1: anchor.ai + 1, b0: anchor.bi, b1: anchor.bi + 1 });
        }
        curA = anchor.ai + 1;
        curB = anchor.bi + 1;
      }
      if (endA > curA || endB > curB) {
        ops.push({
          type: endA > curA && endB > curB ? 'replace' : endA > curA ? 'delete' : 'insert',
          a0: curA,
          a1: endA,
          b0: curB,
          b1: endB,
        });
      }
    } else {
      approximate = true;
      ops.push({ type: 'replace', a0: start, a1: endA, b0: start, b1: endB });
    }
  }

  if (endA < a.length) {
    ops.push({ type: 'equal', a0: endA, a1: a.length, b0: endB, b1: b.length });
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
    if (p.trim()) {
      try {
        regexes.push(new RegExp(p, 'g'));
      } catch {
        // ignore invalid user regex
      }
    }
  }
  const lk = leftRaw.map((l) => normalizeLine(l, opts, regexes));
  const rk = rightRaw.map((r) => normalizeLine(r, opts, regexes));
  const { ops, approximate } = lcsDiffOps(lk, rk);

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

function globToRegex(mask: string): RegExp {
  const escaped = mask
    .trim()
    .replace(/\\/g, '/')
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replace(/\*\*/g, '::DOUBLE_STAR::')
    .replace(/\*/g, '[^/]*')
    .replace(/\?/g, '[^/]')
    .replace(/::DOUBLE_STAR::/g, '.*');
  return new RegExp(`^${escaped}$`, 'i');
}

interface CompiledMask {
  hasSlash: boolean;
  re: RegExp;
}

function compileMaskList(masks: string[]): CompiledMask[] {
  const out: CompiledMask[] = [];
  for (const raw of masks) {
    const m = raw.trim();
    if (!m) continue;
    out.push({ hasSlash: m.includes('/'), re: globToRegex(m) });
  }
  return out;
}

function matchesCompiledMasks(relPath: string, name: string, masks: CompiledMask[]): boolean {
  let segs: string[] | null = null;
  for (const cm of masks) {
    if (cm.hasSlash) {
      if (cm.re.test(relPath)) return true;
    } else {
      if (cm.re.test(name)) return true;
      if (!segs) segs = relPath.split('/');
      if (segs.some((s) => cm.re.test(s))) return true;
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
        const [dl, dr] = await Promise.all([readTextFileWeb(l.fullPath), readTextFileWeb(r.fullPath)]);
        const diff = diffTextsWeb(dl.content, dr.content, opts.textRules);
        item.sameContent = diff.stats.changedLines + diff.stats.leftOnlyLines + diff.stats.rightOnlyLines === 0;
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
          detail = FOLDER_DETAIL_UNREADABLE;
          contentDiff = false;
        } else if (sameContent) {
          status = 'same';
        } else if (l.modifiedMs - r.modifiedMs > tolMs) {
          status = 'leftNewer';
          detail = opts.criteria === 'timestampSize'
            ? (l.size !== r.size ? '大小不同 · 左侧较新 / Size differs · left newer' : '左侧较新 / Left newer')
            : '二进制内容不同 / Binary content differs';
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else if (r.modifiedMs - l.modifiedMs > tolMs) {
          status = 'rightNewer';
          detail = opts.criteria === 'timestampSize'
            ? (l.size !== r.size ? '大小不同 · 右侧较新 / Size differs · right newer' : '右侧较新 / Right newer')
            : '二进制内容不同 / Binary content differs';
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else {
          status = 'diff';
          detail = '内容不同 / Content differs';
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
    totalItems: 0, sameFiles: 0, diffFiles: 0, contentDiffFiles: 0, leftNewerFiles: 0, rightNewerFiles: 0,
    leftOrphanFiles: 0, rightOrphanFiles: 0, totalLeftBytes: 0, totalRightBytes: 0,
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
    else stats.diffFiles++;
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

  const truncatedSkipReason =
    '目录扫描因条目或深度上限被截断，出于安全已禁用镜像删除 / Directory listing was truncated — mirror deletion disabled for safety';

  for (const e of cmp.entries) {
    if (e.isDir || e.status === 'same') continue;
    const ls = e.left?.size ?? 0;
    const rs = e.right?.size ?? 0;
    let action: SyncActionKind | null = null;
    let reason = '';
    let size = 0;

    if (preset === 'updateLeftToRight' && (e.status === 'leftOrphan' || e.status === 'leftNewer' || e.status === 'diff')) {
      action = 'copyLeftToRight'; size = ls; reason = '更新右侧 / Update right';
    } else if (preset === 'updateRightToLeft' && (e.status === 'rightOrphan' || e.status === 'rightNewer' || e.status === 'diff')) {
      action = 'copyRightToLeft'; size = rs; reason = '更新左侧 / Update left';
    } else if (preset === 'mirrorLeftToRight') {
      if (e.status === 'rightOrphan') {
        if (isTruncated) {
          action = 'skip'; size = rs; reason = truncatedSkipReason;
        } else {
          action = 'deleteRight'; size = rs; reason = '镜像删除右侧 / Mirror: delete right';
        }
      } else {
        action = 'copyLeftToRight'; size = ls; reason = '镜像同步到右侧 / Mirror to right';
      }
    } else if (preset === 'mirrorRightToLeft') {
      if (e.status === 'leftOrphan') {
        if (isTruncated) {
          action = 'skip'; size = ls; reason = truncatedSkipReason;
        } else {
          action = 'deleteLeft'; size = ls; reason = '镜像删除左侧 / Mirror: delete left';
        }
      } else {
        action = 'copyRightToLeft'; size = rs; reason = '镜像同步到左侧 / Mirror to left';
      }
    } else if (preset === 'twoWayUpdate') {
      if (e.status === 'leftOrphan' || e.status === 'leftNewer') { action = 'copyLeftToRight'; size = ls; reason = '双向同步 → 右侧 / Two-way sync → right'; }
      else if (e.status === 'rightOrphan' || e.status === 'rightNewer') { action = 'copyRightToLeft'; size = rs; reason = '双向同步 → 左侧 / Two-way sync → left'; }
      else { action = 'conflict'; size = Math.max(ls, rs); reason = '双方同时修改（冲突） / Changed on both sides (conflict)'; }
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
  const sampleLen = Math.min(bytes.length, 8192);
  for (let i = 0; i < sampleLen; i++) {
    if (bytes[i] === 0) return false;
  }
  return true;
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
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
): Promise<FolderMergePlan> {
  const t0 = performance.now();
  const [lScan, bScan, rScan] = await Promise.all([
    scanFolderWeb(leftRoot),
    scanFolderWeb(baseRoot),
    scanFolderWeb(rightRoot),
  ]);
  const lm = lScan.entries;
  const bm = bScan.entries;
  const rm = rScan.entries;
  const truncated = Boolean(lScan.truncated || bScan.truncated || rScan.truncated);
  const keys = Array.from(new Set([...lm.keys(), ...bm.keys(), ...rm.keys()])).sort();
  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);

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
    const parentRel = parts.slice(0, -1).join('/');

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
      const [lb, bb, rb] = await Promise.all([
        l ? readRawBytesWeb(l.fullPath).catch(() => null) : Promise.resolve(null),
        b ? readRawBytesWeb(b.fullPath).catch(() => null) : Promise.resolve(null),
        r ? readRawBytesWeb(r.fullPath).catch(() => null) : Promise.resolve(null),
      ]);
      const sample = lb ?? rb ?? bb;
      isText = sample ? sample.length <= 4 * 1024 * 1024 && isLikelyTextBytes(sample) : false;

      if ((l && !lb) || (b && !bb) || (r && !rb)) {
        // A side exists but could not be read: never treat it as missing (would plan a delete)
        status = 'conflict';
        autoMergeable = false;
        action = 'unresolved';
        detail = FOLDER_DETAIL_UNREADABLE;
      } else if (bb && lb && rb) {
        const lEqB = bytesEqual(lb, bb);
        const rEqB = bytesEqual(rb, bb);
        const lEqR = bytesEqual(lb, rb);
        if (lEqB && rEqB) {
          status = 'unchanged';
          action = 'takeBase';
        } else if (!lEqB && rEqB) {
          status = 'changedLeft';
          action = 'takeLeft';
        } else if (lEqB && !rEqB) {
          status = 'changedRight';
          action = 'takeRight';
        } else if (lEqR) {
          status = 'changedBothSame';
          action = 'takeLeft';
        } else {
          status = 'conflict';
          if (isText) {
            const mergeRes = mergeThreeWayWeb(decUtf8(lb), decUtf8(bb), decUtf8(rb));
            autoMergeable = mergeRes.conflictCount === 0;
            action = autoMergeable ? 'mergeText' : 'unresolved';
            detail = autoMergeable
              ? `可自动三路文本合并（${mergeRes.autoMergedCount} 处非重叠改动） / Auto-mergeable (${mergeRes.autoMergedCount} non-overlapping changes)`
              : `存在 ${mergeRes.conflictCount} 处文本冲突 / ${mergeRes.conflictCount} text conflict(s)`;
          } else {
            autoMergeable = false;
            action = 'unresolved';
            detail = '两侧二进制文件同时改动 / Binary file changed on both sides';
          }
        }
      } else if (!bb && lb && rb) {
        if (bytesEqual(lb, rb)) {
          status = 'addedBothSame';
          action = 'takeLeft';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = '两侧同时新增同名但内容不同的文件 / Added on both sides with different content';
        }
      } else if (!bb && lb && !rb) {
        status = 'addedLeft';
        action = 'takeLeft';
      } else if (!bb && !lb && rb) {
        status = 'addedRight';
        action = 'takeRight';
      } else if (bb && !lb && !rb) {
        status = 'deletedBoth';
        action = 'delete';
      } else if (bb && !lb && rb) {
        if (bytesEqual(rb, bb)) {
          status = 'deletedLeft';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = '左侧删除但右侧有修改 / Deleted on left, modified on right';
        }
      } else if (bb && lb && !rb) {
        if (bytesEqual(lb, bb)) {
          status = 'deletedRight';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = '右侧删除但左侧有修改 / Deleted on right, modified on left';
        }
      }

      stats.totalFiles++;
      if (status === 'unchanged') stats.unchanged++;
      else if (status === 'changedLeft') stats.changedLeft++;
      else if (status === 'changedRight') stats.changedRight++;
      else if (status === 'changedBothSame') stats.changedBothSame++;
      else if (status === 'conflict') {
        stats.conflicts++;
        if (autoMergeable) stats.autoMergeableConflicts++;
      } else if (status === 'addedLeft') stats.addedLeft++;
      else if (status === 'addedRight') stats.addedRight++;
      else if (status === 'addedBothSame') stats.addedBothSame++;
      else if (status === 'deletedLeft') stats.deletedLeft++;
      else if (status === 'deletedRight') stats.deletedRight++;
      else if (status === 'deletedBoth') stats.deletedBoth++;
    }

    entries.push({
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
    });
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
        reason: e.detail || '未解决的三方合并冲突 / Unresolved three-way merge conflict',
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
        const [ld, bd, rd] = await Promise.all([
          readTextFileWeb(e.left.fullPath),
          readTextFileWeb(e.base.fullPath),
          readTextFileWeb(e.right.fullPath),
        ]);
        const merged = mergeThreeWayWeb(ld.content, bd.content, rd.content);
        if (merged.conflictCount > 0) {
          report.conflicts.push({
            relPath: e.relPath,
            reason: `自动合并存在 ${merged.conflictCount} 处冲突 / Auto-merge has ${merged.conflictCount} conflict(s)`,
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
  const delim = delimiter === '\\t' || delimiter === 'tab' ? '\t' : delimiter || (text.split('\n')[0]?.includes('\t') ? '\t' : ',');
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
  const cols = Math.max(...all.map((r) => r.length));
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
    const cols = Math.max(
      l.headers.length,
      r.headers.length,
      ...l.rows.map((x) => x.length),
      ...r.rows.map((x) => x.length),
      0,
    );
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
  const isEn = activeLocale.value === 'en-US';
  const lang = isEn ? 'en' : 'zh-CN';
  const docTitle = isEn ? 'ClearDiff Table Compare Report' : '明镜比对 ClearDiff 表格对比报告';
  const headingPrefix = isEn ? 'Table Compare' : '表格对比';
  const statusMap: Record<string, string> = isEn
    ? { same: 'Same', diff: 'Diff', leftOnly: 'Left Only', rightOnly: 'Right Only' }
    : { same: '相同', diff: '差异', leftOnly: '仅左侧', rightOnly: '仅右侧' };
  const rows = onlyDiffs ? result.rows.filter((r) => r.status !== 'same') : result.rows;
  const baseHeaders = isEn ? ['Status', 'L#', 'R#'] : ['状态', '左行号', '右行号'];
  const ths = [...baseHeaders, ...result.headers].map((h) => `<th>${esc(h)}</th>`).join('');
  const s = result.stats;
  const summaryHtml = isEn
    ? `<div class="summary"><span>Total Rows: <strong>${s.totalRows}</strong></span><span>Same: <strong>${s.sameRows}</strong></span><span>Diff Rows: <strong>${s.diffRows}</strong></span><span>Left Only: <strong>${s.leftOnlyRows}</strong></span><span>Right Only: <strong>${s.rightOnlyRows}</strong></span><span>Diff Cells: <strong>${s.diffCells}</strong></span></div>`
    : `<div class="summary"><span>总行数：<strong>${s.totalRows}</strong></span><span>相同：<strong>${s.sameRows}</strong></span><span>差异行：<strong>${s.diffRows}</strong></span><span>仅左侧：<strong>${s.leftOnlyRows}</strong></span><span>仅右侧：<strong>${s.rightOnlyRows}</strong></span><span>差异单元格：<strong>${s.diffCells}</strong></span></div>`;
  const trs = rows
    .map((r) => {
      const tds = r.cells
        .map((c) => {
          const val = c.equal ? (c.left ?? '') : `${c.left ?? ''} ⇒ ${c.right ?? ''}`;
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

export async function findHexPatternWeb(
  path: string,
  pattern: number[],
  startOffset: number,
): Promise<number | null> {
  if (!pattern || pattern.length === 0) return null;
  const pat = pattern.map((b) => b & 0xff);
  const src = await openByteSourceWeb(path);
  const start = Math.max(0, Math.floor(startOffset) || 0);
  const overlap = pat.length - 1;
  for (let base = start; base + pat.length <= src.size; base += SLICE_CHUNK_BYTES) {
    // Read chunk plus (pattern.length - 1) overlap bytes so matches spanning chunk boundaries are found
    const bytes = await src.read(base, SLICE_CHUNK_BYTES + overlap);
    const lastStart = Math.min(SLICE_CHUNK_BYTES - 1, bytes.length - pat.length);
    for (let i = 0; i <= lastStart; i++) {
      let ok = true;
      for (let j = 0; j < pat.length; j++) {
        if (bytes[i + j] !== pat[j]) {
          ok = false;
          break;
        }
      }
      if (ok) return base + i;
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
          activeLocale.value === 'en-US'
            ? `Failed to decode image${suffix}: file may be corrupted or an unsupported format`
            : `图片解码失败${suffix}：文件可能已损坏或格式不受支持`,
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
  if (!(w > 0 && h > 0)) {
    throw new Error(
      activeLocale.value === 'en-US'
        ? `Invalid image dimensions (${w} × ${h}) for ${label}`
        : `图片尺寸无效（${w} × ${h}）：${label}`,
    );
  }
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  const ctx = c.getContext('2d');
  if (!ctx) {
    throw new Error(
      activeLocale.value === 'en-US'
        ? 'Failed to initialize 2D canvas context for image comparison'
        : '无法初始化 2D 画布上下文以进行图片对比',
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

  const diffCanvas = document.createElement('canvas');
  diffCanvas.width = outW;
  diffCanvas.height = outH;
  const dCtx = diffCanvas.getContext('2d');
  if (!dCtx) {
    throw new Error(
      activeLocale.value === 'en-US'
        ? 'Failed to initialize 2D canvas context for diff image rendering'
        : '无法初始化 2D 画布上下文以生成差异图',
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
  const specs: Array<[string, string, string, string]> = [
    ['format', 'Format', left.format, right.format],
    ['dimensions', 'Dimensions', `${left.width} × ${left.height}`, `${right.width} × ${right.height}`],
    ['colorType', 'Color Type', left.colorType, right.colorType],
    ['bitsPerPixel', 'Bits/Pixel', String(left.bitsPerPixel), String(right.bitsPerPixel)],
    ['hasAlpha', 'Alpha Channel', String(left.hasAlpha), String(right.hasAlpha)],
    ['fileSize', 'File Size', String(left.fileSize), String(right.fileSize)],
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
  const rowsHtml = diff.rows
    .map((r) => {
      const lc = r.kind === 'changed' || r.kind === 'leftOnly' ? 'del' : r.kind === 'rightOnly' ? 'empty' : '';
      const rc = r.kind === 'changed' || r.kind === 'rightOnly' ? 'add' : r.kind === 'leftOnly' ? 'empty' : '';
      return `<tr><td class="ln">${r.leftLineNo ?? ''}</td><td class="${lc}"><pre>${esc(r.leftText ?? '')}</pre></td><td class="ln">${r.rightLineNo ?? ''}</td><td class="${rc}"><pre>${esc(r.rightText ?? '')}</pre></td></tr>`;
    })
    .join('\n');
  return `<!DOCTYPE html><html lang="zh-CN"><head><meta charset="UTF-8"><title>${esc(title)}</title><style>body{margin:0;background:#1e1f22;color:#dfe1e5;font-family:sans-serif}table{width:100%;border-collapse:collapse;font-family:monospace;font-size:12px}td{border-bottom:1px solid #2c2e33;padding:2px 6px}pre{margin:0;white-space:pre-wrap}.ln{width:48px;text-align:right;color:#6f737a;background:#24262b}.del{background:rgba(239,68,68,.18)}.add{background:rgba(16,185,129,.18)}.empty{background:#23252a}</style></head><body><h2 style="padding:12px 16px;margin:0;background:#2b2d30">${esc(title)} (${esc(leftLabel)} vs ${esc(rightLabel)})</h2><table><tbody>${rowsHtml}</tbody></table></body></html>`;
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

export async function downloadOrSaveReportWeb(filename: string, content: string, mime = 'text/html'): Promise<string> {
  const harmony = getHarmonyBridge();
  if (harmony) {
    return harmony.saveFile(filename, bytesToBase64(encUtf8(content)), mime);
  }
  const blob = new Blob([content], { type: `${mime};charset=utf-8` });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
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

async function sha256BytesWeb(bytes: Uint8Array): Promise<string> {
  if (typeof crypto !== 'undefined' && crypto.subtle) {
    const copy = new Uint8Array(bytes.byteLength);
    copy.set(bytes);
    const digest = await crypto.subtle.digest('SHA-256', copy.buffer);
    return Array.from(new Uint8Array(digest))
      .map((b) => b.toString(16).padStart(2, '0'))
      .join('');
  }
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  for (let i = 0; i < bytes.length; i++) {
    h1 ^= bytes[i];
    h1 = Math.imul(h1, 0x01000193);
    h2 = Math.imul(h2 ^ bytes[i], 0x85ebca6b);
  }
  return `${(h1 >>> 0).toString(16).padStart(8, '0')}${(h2 >>> 0).toString(16).padStart(8, '0')}`;
}

export async function findDuplicateFilesWeb(root: string): Promise<DuplicateGroup[]> {
  const { entries: map } = await scanFolderWeb(root);
  const bySize = new Map<number, WebFsItem[]>();
  for (const item of map.values()) {
    if (item.isDir || item.size === 0) continue;
    const list = bySize.get(item.size);
    if (list) list.push(item);
    else bySize.set(item.size, [item]);
  }
  const groups: DuplicateGroup[] = [];
  for (const [size, items] of bySize.entries()) {
    if (items.length < 2) continue;
    const byHash = new Map<string, string[]>();
    for (const item of items) {
      try {
        const bytes = await readRawBytesWeb(item.fullPath);
        const hash = await sha256BytesWeb(bytes);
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
  const rows = result.files
    .map(
      (f) =>
        `<tr><td>${esc(f.status)}</td><td>${esc(f.path)}</td><td style="color:#34d399">+${f.additions}</td><td style="color:#f87171">-${f.deletions}</td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="zh-CN"><head><meta charset="UTF-8"><title>ClearDiff Git Report</title><style>body{background:#1e1f22;color:#dfe1e5;font-family:sans-serif;margin:0}table{width:100%;border-collapse:collapse}th,td{padding:7px 12px;border-bottom:1px solid #323438;text-align:left}</style></head><body><h2 style="padding:14px 16px;margin:0;background:#2b2d30">ClearDiff Git Diff: ${esc(repoRoot)} (${esc(result.leftRef)} ⇄ ${esc(result.rightRef)})</h2><table><thead><tr><th>Status</th><th>Path</th><th>+</th><th>-</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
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
