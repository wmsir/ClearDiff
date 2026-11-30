import type {
  AlignedDiffRow,
  DemoPathsDto,
  DiffHunkSummary,
  DiffRowKind,
  FolderCompareOptions,
  FolderCompareResult,
  FolderDiffStatus,
  FolderEntryNode,
  HexBytePatch,
  HexDiffRange,
  HexPageResult,
  HexScanSummary,
  ImageCompareResult,
  InlineSpan,
  MergeHunk,
  SessionKind,
  SessionStoreData,
  SyncActionItem,
  SyncActionKind,
  SyncExecutionReport,
  SyncPlan,
  SyncPreset,
  TableAlignedRow,
  TableCellDiff,
  TableCompareOptions,
  TableCompareResult,
  TextDiffOptions,
  TextDiffResult,
  TextFileDocument,
  TextFileStats,
  ThreeWayMergeResult,
} from './types';

export interface HarmonyBridgeApi {
  getPlatform(): string;
  getAppVersion(): string;
  readStorage(): string;
  writeStorage(json: string): boolean;
  pickFile(title: string): Promise<string>;
  pickFolder(title: string): Promise<string>;
  saveFile(filename: string, contentBase64: string, mimeType: string): Promise<string>;
  readFileBase64(uriOrPath: string): Promise<string>;
  writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean>;
  listDirectoryJson(dirPath: string): Promise<string>;
  copyFile(srcPath: string, dstPath: string): Promise<boolean>;
  deletePath(targetPath: string): Promise<boolean>;
  openExternalUrl(url: string): Promise<boolean>;
  windowAction(action: string): Promise<void>;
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
  if (DEMO_FILES.size > 0) return;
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
  b1.set(encUtf8('\xde\xad\xbe\xefEND_OF_IMAGE'), 240);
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
  };
}

export async function readRawBytesWeb(path: string): Promise<Uint8Array> {
  ensureDemoSeeded();
  if (DEMO_FILES.has(path)) {
    return DEMO_FILES.get(path)!;
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const b64 = await harmony.readFileBase64(path);
    if (b64) return base64ToBytes(b64);
  }
  throw new Error(`无法读取文件: ${path}`);
}

export async function writeRawBytesWeb(path: string, bytes: Uint8Array): Promise<void> {
  ensureDemoSeeded();
  if (path.startsWith('demo://')) {
    DEMO_FILES.set(path, bytes);
    DEMO_MTIMES.set(path, Date.now());
    return;
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const ok = await harmony.writeFileBase64(path, bytesToBase64(bytes));
    if (!ok) {
      await harmony.saveFile(path.split(/[\\/]/).pop() || 'cleardiff.txt', bytesToBase64(bytes), 'application/octet-stream');
    }
    return;
  }
  DEMO_FILES.set(path, bytes);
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

export async function readTextFileWeb(path: string): Promise<TextFileDocument> {
  const bytes = await readRawBytesWeb(path);
  const content = decUtf8(bytes).replace(/\r\n/g, '\n');
  const lines = content === '' ? 0 : content.split('\n').length;
  return {
    path,
    fileName: path.split(/[\\/]/).pop() || path,
    content,
    encoding: 'UTF-8',
    hasBom: bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf,
    lineEnding: 'LF',
    byteSize: bytes.length,
    lineCount: lines,
    language: detectLanguage(path),
    isBinary: false,
    readOnly: false,
    modifiedMs: DEMO_MTIMES.get(path) ?? Date.now(),
  };
}

export async function saveTextFileWeb(
  path: string,
  content: string,
  encoding: string,
  lineEnding: string,
  withBom: boolean,
): Promise<TextFileStats> {
  const formatted = lineEnding === 'CRLF' ? content.replace(/\n/g, '\r\n') : content;
  const bytes = encUtf8(formatted);
  await writeRawBytesWeb(path, bytes);
  return {
    path,
    byteSize: bytes.length,
    lineCount: content === '' ? 0 : content.split('\n').length,
    encoding,
    hasBom: withBom,
    lineEnding,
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

function lcsDiffOps(a: string[], b: string[]): DiffOp[] {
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
      ops.push({ type: 'replace', a0: start, a1: endA, b0: start, b1: endB });
    }
  }

  if (endA < a.length) {
    ops.push({ type: 'equal', a0: endA, a1: a.length, b0: endB, b1: b.length });
  }
  return ops;
}

function computeInlineWeb(left: string, right: string): [InlineSpan[], InlineSpan[]] {
  if (left.length > 1000 || right.length > 1000) {
    return [[{ text: left, changed: true }], [{ text: right, changed: true }]];
  }
  const a = Array.from(left);
  const b = Array.from(right);
  const ops = lcsDiffOps(a, b);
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
  const ops = lcsDiffOps(lk, rk);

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
      const lenA = op.a1 - op.a0;
      const lenB = op.b1 - op.b0;
      const pair = Math.max(lenA, lenB);
      const hunkId = hunks.length;
      const hunkKind: DiffRowKind =
        lenA > 0 && lenB > 0 ? 'changed' : lenA > 0 ? 'leftOnly' : 'rightOnly';
      hunks.push({
        id: hunkId,
        startRow: rows.length,
        endRow: rows.length + pair - 1,
        leftStartLine: op.a0 + 1,
        leftLineCount: lenA,
        rightStartLine: op.b0 + 1,
        rightLineCount: lenB,
        kind: hunkKind,
      });
      for (let k = 0; k < pair; k++) {
        const hasL = k < lenA;
        const hasR = k < lenB;
        if (hasL && hasR) {
          const lt = leftRaw[op.a0 + k].replace(/\r$/, '');
          const rt = rightRaw[op.b0 + k].replace(/\r$/, '');
          const [ls, rs] = opts.computeInline ? computeInlineWeb(lt, rt) : [null, null];
          stats.changedLines++;
          rows.push({
            rowIndex: rows.length,
            kind: 'changed',
            hunkId,
            leftLineNo: op.a0 + k + 1,
            rightLineNo: op.b0 + k + 1,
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
            leftLineNo: op.a0 + k + 1,
            rightLineNo: null,
            leftText: leftRaw[op.a0 + k].replace(/\r$/, ''),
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
            rightLineNo: op.b0 + k + 1,
            leftText: null,
            rightText: rightRaw[op.b0 + k].replace(/\r$/, ''),
            leftSpans: null,
            rightSpans: null,
          });
        }
      }
    }
  }
  stats.totalRows = rows.length;
  stats.totalHunks = hunks.length;
  return { rows, hunks, stats };
}

// ---------- 3-Way Merge Engine ----------

export function mergeThreeWayWeb(left: string, base: string, right: string): ThreeWayMergeResult {
  const ll = left === '' ? [] : left.replace(/\r\n/g, '\n').split('\n');
  const bl = base === '' ? [] : base.replace(/\r\n/g, '\n').split('\n');
  const rl = right === '' ? [] : right.replace(/\r\n/g, '\n').split('\n');

  const lOps = lcsDiffOps(bl, ll).filter((o) => o.type !== 'equal');
  const rOps = lcsDiffOps(bl, rl).filter((o) => o.type !== 'equal');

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
}

async function scanFolderWeb(root: string): Promise<Map<string, WebFsItem>> {
  ensureDemoSeeded();
  const map = new Map<string, WebFsItem>();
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
    return map;
  }

  const harmony = getHarmonyBridge();
  if (harmony) {
    const raw = await harmony.listDirectoryJson(root);
    const parsed = JSON.parse(raw || '[]') as WebFsItem[];
    for (const item of parsed) {
      map.set(item.relPath, item);
    }
  }
  return map;
}

export async function compareFoldersWeb(
  leftRoot: string,
  rightRoot: string,
  opts: FolderCompareOptions,
): Promise<FolderCompareResult> {
  const t0 = performance.now();
  const [lm, rm] = await Promise.all([scanFolderWeb(leftRoot), scanFolderWeb(rightRoot)]);
  const keys = Array.from(new Set([...lm.keys(), ...rm.keys()])).sort();
  const tolMs = (opts.timestampToleranceSecs || 2) * 1000;

  const entries: FolderEntryNode[] = [];
  for (const rel of keys) {
    const l = lm.get(rel);
    const r = rm.get(rel);
    const isDir = Boolean(l?.isDir || r?.isDir);
    const parts = rel.split('/');
    const name = parts[parts.length - 1];
    const parentRel = parts.slice(0, -1).join('/');

    let status: FolderDiffStatus = 'same';
    let detail: string | null = null;
    if (l && r) {
      if (!isDir) {
        let sameContent = false;
        if (opts.criteria !== 'timestampSize') {
          try {
            const bl = await readRawBytesWeb(l.fullPath);
            const br = await readRawBytesWeb(r.fullPath);
            sameContent = bl.length === br.length && bl.every((v, i) => v === br[i]);
          } catch {
            sameContent = l.size === r.size;
          }
        } else {
          sameContent = l.size === r.size && Math.abs(l.modifiedMs - r.modifiedMs) <= tolMs;
        }
        if (sameContent) {
          status = 'same';
        } else if (l.modifiedMs - r.modifiedMs > tolMs) {
          status = 'leftNewer';
          detail = '左侧较新';
        } else if (r.modifiedMs - l.modifiedMs > tolMs) {
          status = 'rightNewer';
          detail = '右侧较新';
        } else {
          status = 'diff';
          detail = '内容不同';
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
      depth: parts.length - 1,
      isDir,
      isArchive: !isDir && /\.(zip|jar|war)$/i.test(name),
      status,
      left: l ? { fullPath: l.fullPath, size: l.size, modifiedMs: l.modifiedMs, isDir: l.isDir, isArchiveEntry: false } : null,
      right: r ? { fullPath: r.fullPath, size: r.size, modifiedMs: r.modifiedMs, isDir: r.isDir, isArchiveEntry: false } : null,
      detail,
    });
  }

  // Bubble child status to parent dirs
  const dirAgg = new Map<string, FolderDiffStatus>();
  for (const e of entries) {
    if (e.isDir) continue;
    let p = e.parentRel;
    while (p) {
      const cur = dirAgg.get(p) ?? 'same';
      dirAgg.set(p, cur === 'same' ? e.status : cur === e.status || e.status === 'same' ? cur : 'diff');
      p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
    }
  }
  for (const e of entries) {
    if (e.isDir && e.left && e.right && dirAgg.has(e.relPath)) {
      e.status = dirAgg.get(e.relPath)!;
    }
  }

  const stats = {
    totalItems: 0, sameFiles: 0, diffFiles: 0, leftNewerFiles: 0, rightNewerFiles: 0,
    leftOrphanFiles: 0, rightOrphanFiles: 0, totalLeftBytes: 0, totalRightBytes: 0,
    elapsedMs: Math.round(performance.now() - t0),
  };
  for (const e of entries) {
    if (e.isDir) continue;
    stats.totalItems++;
    stats.totalLeftBytes += e.left?.size ?? 0;
    stats.totalRightBytes += e.right?.size ?? 0;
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
    leftIsArchive: false,
    rightIsArchive: false,
    entries,
    stats,
  };
}

export async function planFolderSyncWeb(
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  opts: FolderCompareOptions,
): Promise<SyncPlan> {
  const cmp = await compareFoldersWeb(leftRoot, rightRoot, opts);
  const items: SyncActionItem[] = [];
  let copyToRightCount = 0;
  let copyToLeftCount = 0;
  let deleteLeftCount = 0;
  let deleteRightCount = 0;
  let conflictCount = 0;
  let totalTransferBytes = 0;

  for (const e of cmp.entries) {
    if (e.isDir || e.status === 'same') continue;
    const ls = e.left?.size ?? 0;
    const rs = e.right?.size ?? 0;
    let action: SyncActionKind | null = null;
    let reason = '';
    let size = 0;

    if (preset === 'updateLeftToRight' && (e.status === 'leftOrphan' || e.status === 'leftNewer' || e.status === 'diff')) {
      action = 'copyLeftToRight'; size = ls; reason = '更新右侧';
    } else if (preset === 'updateRightToLeft' && (e.status === 'rightOrphan' || e.status === 'rightNewer' || e.status === 'diff')) {
      action = 'copyRightToLeft'; size = rs; reason = '更新左侧';
    } else if (preset === 'mirrorLeftToRight') {
      if (e.status === 'rightOrphan') { action = 'deleteRight'; size = rs; reason = '镜像删除右侧'; }
      else { action = 'copyLeftToRight'; size = ls; reason = '镜像同步到右侧'; }
    } else if (preset === 'mirrorRightToLeft') {
      if (e.status === 'leftOrphan') { action = 'deleteLeft'; size = ls; reason = '镜像删除左侧'; }
      else { action = 'copyRightToLeft'; size = rs; reason = '镜像同步到左侧'; }
    } else if (preset === 'twoWayUpdate') {
      if (e.status === 'leftOrphan' || e.status === 'leftNewer') { action = 'copyLeftToRight'; size = ls; reason = '双向同步 → 右侧'; }
      else if (e.status === 'rightOrphan' || e.status === 'rightNewer') { action = 'copyRightToLeft'; size = rs; reason = '双向同步 → 左侧'; }
      else { action = 'conflict'; size = Math.max(ls, rs); reason = '双方同时修改（冲突）'; }
    }
    if (action) {
      if (action === 'copyLeftToRight') { copyToRightCount++; totalTransferBytes += size; }
      else if (action === 'copyRightToLeft') { copyToLeftCount++; totalTransferBytes += size; }
      else if (action === 'deleteLeft') deleteLeftCount++;
      else if (action === 'deleteRight') deleteRightCount++;
      else if (action === 'conflict') conflictCount++;
      items.push({ relPath: e.relPath, isDir: false, action, enabled: action !== 'conflict', size, reason });
    }
  }
  return {
    preset, leftRoot, rightRoot, items,
    copyToRightCount, copyToLeftCount, deleteLeftCount, deleteRightCount, conflictCount, totalTransferBytes,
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
    const lp = `${leftRoot}${sepL}${item.relPath}`;
    const rp = `${rightRoot}${sepR}${item.relPath}`;
    try {
      if (item.action === 'copyLeftToRight') {
        if (harmony && !lp.startsWith('demo://')) await harmony.copyFile(lp, rp);
        else {
          const b = await readRawBytesWeb(lp);
          await writeRawBytesWeb(rp, b);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'copyRightToLeft') {
        if (harmony && !rp.startsWith('demo://')) await harmony.copyFile(rp, lp);
        else {
          const b = await readRawBytesWeb(rp);
          await writeRawBytesWeb(lp, b);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'deleteLeft') {
        if (harmony && !lp.startsWith('demo://')) await harmony.deletePath(lp);
        else DEMO_FILES.delete(lp);
        report.deletedItems++;
      } else if (item.action === 'deleteRight') {
        if (harmony && !rp.startsWith('demo://')) await harmony.deletePath(rp);
        else DEMO_FILES.delete(rp);
        report.deletedItems++;
      }
    } catch (err) {
      report.errors.push(`${item.relPath}: ${String(err)}`);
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
    } else if (ch === '"') {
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

export function compareTableTextsWeb(
  leftText: string,
  rightText: string,
  isJson: boolean,
  opts: TableCompareOptions,
): TableCompareResult {
  const parse = (txt: string): { headers: string[]; rows: string[][] } => {
    if (isJson) {
      const arr = JSON.parse(txt || '[]') as Array<Record<string, unknown>>;
      const headers: string[] = [];
      for (const obj of arr) {
        if (obj && typeof obj === 'object') {
          for (const k of Object.keys(obj)) if (!headers.includes(k)) headers.push(k);
        }
      }
      const rows = arr.map((obj) => headers.map((h) => (obj[h] == null ? '' : String(obj[h]))));
      return { headers, rows };
    }
    const all = parseCsvText(txt, opts.delimiter);
    if (all.length === 0) return { headers: [], rows: [] };
    if (opts.hasHeader) return { headers: all[0], rows: all.slice(1) };
    const cols = Math.max(...all.map((r) => r.length));
    return { headers: Array.from({ length: cols }, (_, i) => `Col ${i + 1}`), rows: all };
  };

  const l = parse(leftText);
  const r = parse(rightText);
  const cols = Math.max(l.headers.length, r.headers.length, ...l.rows.map((x) => x.length), ...r.rows.map((x) => x.length), 0);
  const headers = Array.from({ length: cols }, (_, i) => l.headers[i] || r.headers[i] || `Col ${i + 1}`);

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

  const aligned: TableAlignedRow[] = [];
  const stats = { totalRows: 0, sameRows: 0, diffRows: 0, leftOnlyRows: 0, rightOnlyRows: 0, diffCells: 0 };

  const pushPair = (li: [number, string[]] | null, ri: [number, string[]] | null, keyLabel: string | null) => {
    const cells: TableCellDiff[] = [];
    if (li && ri) {
      let diffC = 0;
      for (let c = 0; c < cols; c++) {
        const lv = li[1][c] ?? '';
        const rv = ri[1][c] ?? '';
        const isEq = eq(lv, rv);
        if (!isEq) diffC++;
        cells.push({ left: lv, right: rv, equal: isEq });
      }
      if (diffC === 0) stats.sameRows++;
      else { stats.diffRows++; stats.diffCells += diffC; }
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: ri[0], status: diffC === 0 ? 'same' : 'diff', keyLabel, cells });
    } else if (li) {
      for (let c = 0; c < cols; c++) cells.push({ left: li[1][c] ?? '', right: null, equal: false });
      stats.leftOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: li[0], rightRowNo: null, status: 'leftOnly', keyLabel, cells });
    } else if (ri) {
      for (let c = 0; c < cols; c++) cells.push({ left: null, right: ri[1][c] ?? '', equal: false });
      stats.rightOnlyRows++;
      aligned.push({ rowIndex: aligned.length, leftRowNo: null, rightRowNo: ri[0], status: 'rightOnly', keyLabel, cells });
    }
  };

  if (opts.keyColumns && opts.keyColumns.length > 0) {
    const makeKey = (row: string[]) => opts.keyColumns.map((c) => {
      const v = opts.ignoreWhitespace ? (row[c] ?? '').trim() : (row[c] ?? '');
      return opts.ignoreCase ? v.toLowerCase() : v;
    }).join(' | ');
    const lb = new Map<string, Array<[number, string[]]>>();
    const rb = new Map<string, Array<[number, string[]]>>();
    const order: string[] = [];
    l.rows.forEach((row, idx) => {
      const k = makeKey(row);
      if (!lb.has(k)) { lb.set(k, []); order.push(k); }
      lb.get(k)!.push([idx + 1, row]);
    });
    r.rows.forEach((row, idx) => {
      const k = makeKey(row);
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
  return { headers, leftSheets: [], rightSheets: [], activeLeftSheet: null, activeRightSheet: null, rows: aligned, stats };
}

// ---------- Hex Compare Engine ----------

export async function scanHexDiffWeb(leftPath: string, rightPath: string): Promise<HexScanSummary> {
  const [lb, rb] = await Promise.all([
    readRawBytesWeb(leftPath).catch(() => new Uint8Array()),
    readRawBytesWeb(rightPath).catch(() => new Uint8Array()),
  ]);
  const maxSize = Math.max(lb.length, rb.length);
  let diffBytes = 0;
  const diffRanges: HexDiffRange[] = [];
  let start: number | null = null;
  for (let i = 0; i < maxSize; i++) {
    const l = i < lb.length ? lb[i] : -1;
    const r = i < rb.length ? rb[i] : -1;
    if (l !== r) {
      diffBytes++;
      if (start === null) start = i;
    } else if (start !== null) {
      diffRanges.push({ startOffset: start, length: i - start });
      start = null;
    }
  }
  if (start !== null) diffRanges.push({ startOffset: start, length: maxSize - start });
  return { leftSize: lb.length, rightSize: rb.length, maxSize, diffBytes, diffRanges, truncatedRanges: false };
}

export async function readHexPageWeb(
  leftPath: string,
  rightPath: string,
  offset: number,
  pageSize: number,
): Promise<HexPageResult> {
  const [lb, rb] = await Promise.all([
    readRawBytesWeb(leftPath).catch(() => new Uint8Array()),
    readRawBytesWeb(rightPath).catch(() => new Uint8Array()),
  ]);
  return {
    offset,
    pageSize,
    leftSize: lb.length,
    rightSize: rb.length,
    leftBytes: Array.from(lb.subarray(offset, offset + pageSize)),
    rightBytes: Array.from(rb.subarray(offset, offset + pageSize)),
  };
}

export async function patchHexFileWeb(path: string, patches: HexBytePatch[]): Promise<number> {
  const orig = await readRawBytesWeb(path).catch(() => new Uint8Array());
  const maxEnd = Math.max(orig.length, ...patches.map((p) => p.offset + 1));
  const next = new Uint8Array(maxEnd);
  next.set(orig, 0);
  for (const p of patches) next[p.offset] = p.value & 0xff;
  await writeRawBytesWeb(path, next);
  return next.length;
}

// ---------- Picture Compare Engine (Canvas 2D Pixel Diff) ----------

function loadImg(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = url;
  });
}

export async function compareImagesWeb(
  leftPath: string,
  rightPath: string,
  tolerance: number,
  ignoreAlpha: boolean,
): Promise<ImageCompareResult> {
  const resolveUrl = async (p: string, side: 'left' | 'right'): Promise<{ url: string; size: number }> => {
    if (p.startsWith('demo://images/')) {
      const url = makeDemoImageDataUrl(p.includes('before') || side === 'left' ? 'left' : 'right');
      return { url, size: Math.round(url.length * 0.75) };
    }
    if (p.startsWith('data:image/')) return { url: p, size: Math.round(p.length * 0.75) };
    const bytes = await readRawBytesWeb(p);
    const ext = (p.split('.').pop() || 'png').toLowerCase();
    const mime = ext === 'jpg' || ext === 'jpeg' ? 'image/jpeg' : ext === 'webp' ? 'image/webp' : 'image/png';
    return { url: `data:${mime};base64,${bytesToBase64(bytes)}`, size: bytes.length };
  };

  const [lRes, rRes] = await Promise.all([resolveUrl(leftPath, 'left'), resolveUrl(rightPath, 'right')]);
  const [lImg, rImg] = await Promise.all([loadImg(lRes.url), loadImg(rRes.url)]);

  const outW = Math.max(lImg.naturalWidth, rImg.naturalWidth, 1);
  const outH = Math.max(lImg.naturalHeight, rImg.naturalHeight, 1);

  const readPixels = (img: HTMLImageElement) => {
    const c = document.createElement('canvas');
    c.width = img.naturalWidth;
    c.height = img.naturalHeight;
    const ctx = c.getContext('2d')!;
    ctx.drawImage(img, 0, 0);
    return ctx.getImageData(0, 0, img.naturalWidth, img.naturalHeight);
  };

  const lData = readPixels(lImg);
  const rData = readPixels(rImg);
  const diffCanvas = document.createElement('canvas');
  diffCanvas.width = outW;
  diffCanvas.height = outH;
  const dCtx = diffCanvas.getContext('2d')!;
  const out = dCtx.createImageData(outW, outH);

  let mismatched = 0;
  let maxDelta = 0;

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
      } else {
        mismatched++;
        maxDelta = 255;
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
  return {
    left: {
      path: leftPath, width: lImg.naturalWidth, height: lImg.naturalHeight,
      format: 'PNG', colorType: 'Rgba8', fileSize: lRes.size, sha256: 'local-canvas', dataUrl: lRes.url,
    },
    right: {
      path: rightPath, width: rImg.naturalWidth, height: rImg.naturalHeight,
      format: 'PNG', colorType: 'Rgba8', fileSize: rRes.size, sha256: 'local-canvas', dataUrl: rRes.url,
    },
    diffDataUrl: diffCanvas.toDataURL('image/png'),
    stats: {
      totalPixels,
      mismatchedPixels: mismatched,
      mismatchPercent: totalPixels === 0 ? 0 : (mismatched / totalPixels) * 100,
      maxChannelDelta: maxDelta,
      identical: sameDimensions && mismatched === 0,
      sameDimensions,
    },
  };
}

// ---------- Storage & Report Helpers ----------

const WEB_STORE_KEY = 'cleardiff_store_v1';

export function loadStoreWeb(): SessionStoreData {
  const harmony = getHarmonyBridge();
  const raw = harmony ? harmony.readStorage() : localStorage.getItem(WEB_STORE_KEY) || '';
  if (raw) {
    try {
      return JSON.parse(raw) as SessionStoreData;
    } catch {
      // ignore corrupted
    }
  }
  return {
    sessions: [],
    recents: [],
    preferences: {
      locale: 'zh-CN',
      theme: 'dark',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: true,
      timestampToleranceSecs: 2,
    },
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
): string {
  const diff = diffTextsWeb(left, right, {
    ignoreCase: false, whitespace: 'exact', ignoreBlankLines: false, ignoreLineEndings: true,
    ignoreComments: false, unimportantRegexes: [], algorithm: 'myers', computeInline: false,
  });
  const out = [`--- ${leftLabel}`, `+++ ${rightLabel}`];
  for (const h of diff.hunks) {
    out.push(`@@ -${h.leftStartLine},${h.leftLineCount} +${h.rightStartLine},${h.rightLineCount} @@`);
    for (let i = h.startRow; i <= h.endRow; i++) {
      const r = diff.rows[i];
      if (!r) continue;
      if (r.leftText != null && (r.kind === 'leftOnly' || r.kind === 'changed')) out.push(`-${r.leftText}`);
      if (r.rightText != null && (r.kind === 'rightOnly' || r.kind === 'changed')) out.push(`+${r.rightText}`);
    }
  }
  return out.join('\n') + '\n';
}

export function exportTextHtmlWeb(
  title: string,
  leftLabel: string,
  rightLabel: string,
  diff: TextDiffResult,
): string {
  const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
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
  const ext = ((leftPath || rightPath).split('.').pop() || '').toLowerCase();
  if (['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico'].includes(ext)) return 'pictureCompare';
  if (['csv', 'tsv', 'xlsx', 'xls'].includes(ext)) return 'tableCompare';
  if (['bin', 'exe', 'dll', 'so', 'dylib', 'wasm', 'dat', 'pdf'].includes(ext)) return 'hexCompare';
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
  URL.revokeObjectURL(url);
  return filename;
}
