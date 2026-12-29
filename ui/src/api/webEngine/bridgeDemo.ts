import type {
  DemoPathsDto,
  SessionKind,
  SessionStoreData,
} from '../types';
import { documentKindFromPath } from '../../utils/documentText';
import { isZipArchivePath } from '../zipXlsxWeb';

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

export function guessMimeFromPath(path: string): string {
  const ext = (path.split('.').pop() || '').toLowerCase();
  if (ext === 'html' || ext === 'htm') return 'text/html;charset=utf-8';
  if (ext === 'csv') return 'text/csv;charset=utf-8';
  if (ext === 'json') return 'application/json;charset=utf-8';
  if (ext === 'xml' || ext === 'svg') return 'application/xml;charset=utf-8';
  if (ext === 'bin' || ext === 'dat') return 'application/octet-stream';
  return 'text/plain;charset=utf-8';
}

export function triggerBrowserBlobDownload(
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

export interface HarmonyFileChunkBase64Dto {
  base64: string;
  bytesRead: number;
  fileSize: number;
  eof: boolean;
}

export interface HarmonyFileChunkResult {
  bytes: Uint8Array;
  bytesRead: number;
  fileSize: number;
  eof: boolean;
}

export interface HarmonyOcrResultDto {
  available: boolean;
  engine: string;
  text: string;
  lines: string[];
  error?: string;
}

export interface HarmonyWatcherResultDto {
  ok: boolean;
  watchedPaths: string[];
  skippedPaths: string[];
  error?: string;
}

export interface HarmonyHttpRequestDto {
  url: string;
  method?: string;
  headers?: Record<string, string>;
  bodyBase64?: string;
  bodyText?: string;
  timeoutMs?: number;
}

export interface HarmonyHttpResponseDto {
  ok: boolean;
  status: number;
  headers: Record<string, string>;
  bodyBase64: string;
  bodyText: string;
  error?: string;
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
  readFileChunkBase64?(
    uriOrPath: string,
    offset: number,
    length: number,
  ): Promise<string | HarmonyFileChunkBase64Dto>;
  writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean>;
  writeFileChunkBase64?(
    uriOrPath: string,
    offset: number,
    base64: string,
    truncate: boolean,
  ): Promise<number>;
  /** In-place byte patch (no truncation). patchesJson = JSON [{offset:number, bytesBase64:string}] */
  patchFileBytes?(uriOrPath: string, patchesJson: string): Promise<boolean>;
  listDirectoryJson(dirPath: string): Promise<string>;
  copyFile(srcPath: string, dstPath: string): Promise<boolean>;
  deletePath(targetPath: string): Promise<boolean>;
  moveToTrash?(targetPath: string): Promise<string | boolean>;
  restoreFromTrash?(trashIdOrPath: string): Promise<string | boolean>;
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
  cancelCurrentScan?(): boolean;
  isScanCancelled?(): boolean;
  resetScanCancel?(): void;
  statPaths?(pathsJson: string): string;
  getHuaweiIapStatus?(): string;
  listHuaweiIapProducts?(): Promise<string>;
  purchaseHuaweiIapProduct?(productId: string, developerPayload?: string): Promise<string>;
  restoreHuaweiIapPurchases?(): Promise<string>;
  runHarmonyOcr?(filePath: string, language?: string): Promise<string>;
  watchLocalPaths?(pathsJson: string): string;
  unwatchLocalPaths?(): void;
  harmonyHttpRequest?(requestJson: string): Promise<string>;
}

declare global {
  interface Window {
    __CLEARDIFF_HARMONY__?: HarmonyBridgeApi;
    __cleardiffHarmonyFileChanged?: (path: string) => void;
  }
}

export function getHarmonyBridge(): HarmonyBridgeApi | null {
  return typeof window !== 'undefined' && window.__CLEARDIFF_HARMONY__
    ? window.__CLEARDIFF_HARMONY__
    : null;
}

const MAX_HARMONY_CHUNK_BYTES = 4 * 1024 * 1024;

/** Reads plain text from HarmonyOS system pasteboard when supported by the native bridge. */
export async function harmonyReadClipboardText(): Promise<string | null> {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.readClipboardText !== 'function') {
    return null;
  }
  const text = await harmony.readClipboardText();
  return typeof text === 'string' ? text : '';
}

/** Moves a file or directory to HarmonyOS recoverable trash when supported by the native bridge. */
export async function harmonyMoveToTrash(path: string): Promise<string | null> {
  const harmony = getHarmonyBridge();
  if (!harmony || !isNativeFsPath(path) || typeof harmony.moveToTrash !== 'function') {
    return null;
  }
  const res = await harmony.moveToTrash(path);
  if (typeof res === 'string') {
    return res.trim() ? res.trim() : null;
  }
  return res ? path : null;
}

/**
 * Reads a bounded binary chunk from a HarmonyOS native file via `readFileChunkBase64`
 * (falling back to `readFileSliceBase64` + `statFileJson`). Returns `null` when no native
 * chunk API is available for the given path.
 */
export async function harmonyReadFileChunk(
  path: string,
  offset: number,
  length: number,
): Promise<HarmonyFileChunkResult | null> {
  const harmony = getHarmonyBridge();
  if (!harmony || !isNativeFsPath(path)) return null;
  const safeOffset = Math.max(0, Math.floor(Number(offset) || 0));
  const safeLen = Math.max(0, Math.min(MAX_HARMONY_CHUNK_BYTES, Math.floor(Number(length) || 0)));

  if (typeof harmony.readFileChunkBase64 === 'function') {
    let raw: string | HarmonyFileChunkBase64Dto;
    try {
      raw = await harmony.readFileChunkBase64(path, safeOffset, safeLen);
    } catch (err) {
      throw friendlyReadError(err);
    }
    const dto: Partial<HarmonyFileChunkBase64Dto> =
      typeof raw === 'string'
        ? (JSON.parse(raw || '{}') as Partial<HarmonyFileChunkBase64Dto>)
        : (raw ?? {});
    const bytes = dto.base64 ? base64ToBytes(dto.base64) : new Uint8Array();
    const bytesRead = typeof dto.bytesRead === 'number' && Number.isFinite(dto.bytesRead)
      ? Math.min(bytes.length, Math.max(0, dto.bytesRead))
      : bytes.length;
    const sliced = bytesRead === bytes.length ? bytes : bytes.subarray(0, bytesRead);
    const fileSize = typeof dto.fileSize === 'number' && Number.isFinite(dto.fileSize)
      ? Math.max(0, dto.fileSize)
      : safeOffset + sliced.length;
    const eof = typeof dto.eof === 'boolean'
      ? dto.eof
      : safeOffset + sliced.length >= fileSize || sliced.length === 0;
    return { bytes: sliced, bytesRead: sliced.length, fileSize, eof };
  }

  if (
    typeof harmony.readFileSliceBase64 === 'function' &&
    typeof harmony.statFileJson === 'function'
  ) {
    const st = await statFileWeb(path, true);
    const fileSize = st ? st.size : 0;
    if (safeOffset >= fileSize || safeLen === 0) {
      return { bytes: new Uint8Array(), bytesRead: 0, fileSize, eof: safeOffset >= fileSize };
    }
    const want = Math.min(safeLen, fileSize - safeOffset);
    const bytes = await readSliceNativeWeb(path, safeOffset, want);
    return {
      bytes,
      bytesRead: bytes.length,
      fileSize,
      eof: safeOffset + bytes.length >= fileSize || bytes.length === 0,
    };
  }

  return null;
}

/**
 * Writes a binary chunk to a HarmonyOS native file via `writeFileChunkBase64` (up to 4 MB per IPC call).
 * Returns total bytes written, or `null` when the native chunk write API is unavailable.
 */
export async function harmonyWriteFileChunk(
  path: string,
  offset: number,
  bytes: Uint8Array,
  truncate = false,
): Promise<number | null> {
  const harmony = getHarmonyBridge();
  if (!harmony || !isNativeFsPath(path) || typeof harmony.writeFileChunkBase64 !== 'function') {
    return null;
  }
  const safeOffset = Math.max(0, Math.floor(Number(offset) || 0));
  if (bytes.byteLength === 0) {
    const written = await harmony.writeFileChunkBase64(path, safeOffset, '', Boolean(truncate));
    return Number(written) || 0;
  }
  let totalWritten = 0;
  for (let pos = 0; pos < bytes.byteLength; pos += MAX_HARMONY_CHUNK_BYTES) {
    const part = bytes.subarray(pos, Math.min(bytes.byteLength, pos + MAX_HARMONY_CHUNK_BYTES));
    const b64 = bytesToBase64(part);
    const written = await harmony.writeFileChunkBase64(
      path,
      safeOffset + pos,
      b64,
      pos === 0 && Boolean(truncate),
    );
    totalWritten += typeof written === 'number' && Number.isFinite(written) ? written : part.byteLength;
  }
  return totalWritten;
}

/** Signals the native HarmonyOS bridge to cancel any active background directory scan. */
export function harmonyCancelScan(): boolean {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.cancelCurrentScan !== 'function') {
    return false;
  }
  try {
    return Boolean(harmony.cancelCurrentScan());
  } catch {
    return false;
  }
}

export function harmonyIsScanCancelled(): boolean {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.isScanCancelled !== 'function') {
    return false;
  }
  try {
    return Boolean(harmony.isScanCancelled());
  } catch {
    return false;
  }
}

export function harmonyResetScanCancel(): void {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.resetScanCancel !== 'function') return;
  try {
    harmony.resetScanCancel();
  } catch {
    // ignore
  }
}

// ---------- Cooperative Scan Job Cancellation Registry ----------

const ACTIVE_SCAN_JOBS = new Map<string, AbortController>();
let scanJobAutoSeq = 1;

export interface RegisteredScanJob {
  jobId: string;
  controller: AbortController;
  signal: AbortSignal;
  cleanup: () => void;
}

export function registerScanJobWeb(
  jobId?: string,
  externalSignal?: AbortSignal,
): RegisteredScanJob {
  if (ACTIVE_SCAN_JOBS.size === 0 && !externalSignal?.aborted) {
    harmonyResetScanCancel();
  }
  const id = (jobId && jobId.trim()) || `scan-${Date.now().toString(36)}-${scanJobAutoSeq++}`;
  const controller = new AbortController();
  const prev = ACTIVE_SCAN_JOBS.get(id);
  if (prev && !prev.signal.aborted) {
    prev.abort();
  }
  ACTIVE_SCAN_JOBS.set(id, controller);

  const onExternalAbort = () => {
    if (!controller.signal.aborted) {
      controller.abort();
    }
  };
  if (externalSignal) {
    if (externalSignal.aborted) {
      controller.abort();
    } else {
      externalSignal.addEventListener('abort', onExternalAbort, { once: true });
    }
  }

  const cleanup = () => {
    if (ACTIVE_SCAN_JOBS.get(id) === controller) {
      ACTIVE_SCAN_JOBS.delete(id);
    }
    if (externalSignal) {
      externalSignal.removeEventListener('abort', onExternalAbort);
    }
  };

  return { jobId: id, controller, signal: controller.signal, cleanup };
}

/**
 * Cooperatively cancels an active web/HarmonyOS scan job by `jobId` (or all active jobs when omitted / `'*'`).
 * Also triggers `harmonyCancelScan()` when running on HarmonyOS.
 */
export function cancelScanJobWeb(jobId?: string): boolean {
  const trimmed = jobId?.trim() ?? '';
  let cancelled = false;
  if (!trimmed || trimmed === '*') {
    for (const [id, ctrl] of Array.from(ACTIVE_SCAN_JOBS.entries())) {
      ACTIVE_SCAN_JOBS.delete(id);
      if (!ctrl.signal.aborted) {
        ctrl.abort();
        cancelled = true;
      }
    }
  } else {
    const ctrl = ACTIVE_SCAN_JOBS.get(trimmed);
    if (ctrl) {
      ACTIVE_SCAN_JOBS.delete(trimmed);
      if (!ctrl.signal.aborted) {
        ctrl.abort();
        cancelled = true;
      }
    }
  }
  const nativeCancelled = harmonyCancelScan();
  return cancelled || nativeCancelled;
}

export function getActiveScanJobIdsWeb(): string[] {
  return Array.from(ACTIVE_SCAN_JOBS.keys());
}

// Built-in virtual demo filesystem for HarmonyOS / Web instant preview
export const DEMO_FILES = new Map<string, Uint8Array>();
export const DEMO_MTIMES = new Map<string, number>();
let demoSeeded = false;

export function encUtf8(s: string): Uint8Array {
  return new TextEncoder().encode(s);
}

export function decUtf8(bytes: Uint8Array): string {
  return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
}

export function bytesToBase64(bytes: Uint8Array): string {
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

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function makeDemoImageDataUrl(variant: 'left' | 'right'): string {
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

export function ensureDemoSeeded(): void {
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
export const FULL_READ_LIMIT_BYTES = 64 * 1024 * 1024;
/** Files above this size are compared / scanned in chunks instead of a full read */
export const LARGE_FILE_THRESHOLD_BYTES = 16 * 1024 * 1024;
/** Chunk size for slice reads (native slice cap is 2 MB) */
export const SLICE_CHUNK_BYTES = 2 * 1024 * 1024;

export const MSG_CANNOT_READ_FILE =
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
export function friendlyReadError(err: unknown): Error {
  const msg = err instanceof Error ? err.message : String(err ?? '');
  if (err instanceof Error && err.name === 'AbortError') return err;
  if (msg.includes(' / ')) return err instanceof Error ? err : new Error(msg);
  return new Error(MSG_CANNOT_READ_FILE);
}

export interface WebFileStat {
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

export function isNativeFsPath(path: string): boolean {
  return Boolean(path) && !path.startsWith('demo://') && !path.startsWith('git::') && !path.includes('!/');
}

/** True when the native layer can stat + slice-read this path */
export function canSliceReadWeb(path: string): boolean {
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
export async function statFileWeb(path: string, strict = false): Promise<WebFileStat | null> {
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
export async function assertFullReadableWeb(path: string): Promise<WebFileStat | null> {
  const st = await statFileWeb(path);
  if (st && !st.isDir && st.size > FULL_READ_LIMIT_BYTES) {
    throw new Error(tooLargeForFullReadMessage(st.size));
  }
  return st;
}

export async function readSliceNativeWeb(path: string, offset: number, length: number): Promise<Uint8Array> {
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


export function createAbortError(): Error {
  const err = new Error('已取消扫描 / Comparison cancelled');
  err.name = 'AbortError';
  return err;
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


export function detectSessionKindWeb(leftPath: string, rightPath: string, basePath?: string): SessionKind {
  if (basePath) return 'textMerge';
  if (documentKindFromPath(leftPath) || documentKindFromPath(rightPath)) return 'textCompare';
  const ext = ((leftPath || rightPath).split('.').pop() || '').toLowerCase();
  if (['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico', 'avif'].includes(ext)) return 'pictureCompare';
  if (['csv', 'tsv', 'xlsx', 'xlsm', 'xls', 'ods'].includes(ext)) return 'tableCompare';
  const isFolderContainer = (p: string): boolean => {
    const clean = p.trim();
    if (!clean || clean.includes('!/')) return false;
    return isZipArchivePath(clean) || /\.(tar|tar\.gz|tgz|cdsnap)$/i.test(clean);
  };
  if (isFolderContainer(leftPath) || isFolderContainer(rightPath)) return 'folderCompare';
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

