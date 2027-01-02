import type {
  DiffBoundingBox,
  FileInfoCompare,
  FileInfoSummary,
  HexAlignedScan,
  HexAlignSegment,
  HexBytePatch,
  HexDiffRange,
  HexPageResult,
  HexResyncOptions,
  HexScanSummary,
  HexSegmentKind,
  ImageCompareResult,
  ImageMetadataCompare,
  ImageMetadataDto,
  MetadataRow,
} from '../types';
import { tr as trWeb } from '../../i18n';
import { computeCrc32Web } from './archiveXlsx';
import {
  assertFullReadableWeb,
  base64ToBytes,
  bytesToBase64,
  createAbortError,
  decUtf8,
  encUtf8,
  friendlyReadError,
  getHarmonyBridge,
  harmonyIsScanCancelled,
  isNativeFsPath,
  makeDemoImageDataUrl,
  registerScanJobWeb,
  SLICE_CHUNK_BYTES,
  statFileWeb,
} from './bridgeDemo';
import {
  hashFileStreamingWeb,
  openByteSourceWeb,
  readRawBytesWeb,
  sha256BytesWeb,
  StreamingSha256,
  writeRawBytesWeb,
  type ByteSourceWeb,
} from './encodingBinary';
import {
  escapeHtmlWeb,
  formatBytesCompactWeb,
  pickLocaleStrings,
  resolveReportLocaleWeb,
  sanitizeImageDataUrlWeb,
  type ReportLocaleCode,
} from './reportHtmlUtil';

// ---------- Hex Compare Engine (Full Multi-Page Streaming Scan & Aligned Resync) ----------

const MAX_HEX_DIFF_RANGES = 200_000;
const HEX_SCAN_DEFAULT_PAGE_BYTES = 256 * 1024; // 256 KB pages
const HEX_SCAN_DEFAULT_MAX_BYTES = 16 * 1024 * 1024; // Safe 16 MB browser cap
const HEX_ALIGN_MAX_SEGMENTS = 50_000;
const HEX_ALIGN_MAX_WINDOW = 64 * 1024;

export interface HexScanOptions {
  signal?: AbortSignal;
  jobId?: string;
  pageSize?: number;
  maxScanBytes?: number;
  onProgress?: (scannedBytes: number, totalBytes: number) => void;
}

export interface HexScanSummaryExtended extends HexScanSummary {
  regions: HexDiffRange[];
  truncated: boolean;
  scannedBytes: number;
  totalBytes: number;
}

export interface HexAlignedScanOptions extends HexResyncOptions {
  signal?: AbortSignal;
  jobId?: string;
  pageSize?: number;
  maxScanBytes?: number;
  onProgress?: (scannedBytes: number, totalBytes: number) => void;
}

export interface HexAlignedScanExtended extends HexAlignedScan {
  regions: HexAlignSegment[];
  scannedBytes: number;
  totalBytes: number;
}

/**
 * Streams both binary files in 256 KB chunks up to a safe 16 MB browser cap (configurable),
 * supporting cooperative cancellation via `jobId` / `AbortSignal` and explicitly reporting
 * `{ regions, truncated, scannedBytes, totalBytes }` alongside all `HexScanSummary` fields.
 */
export async function scanHexDiffWeb(
  leftPath: string,
  rightPath: string,
  options?: HexScanOptions,
): Promise<HexScanSummaryExtended> {
  const job = registerScanJobWeb(options?.jobId, options?.signal);
  const checkCancelled = () => {
    if (job.signal.aborted || harmonyIsScanCancelled()) {
      throw createAbortError();
    }
  };
  try {
    checkCancelled();
    const [ls, rs] = await Promise.all([
      openByteSourceWeb(leftPath, true),
      openByteSourceWeb(rightPath, true),
    ]);
    checkCancelled();
    const maxSize = Math.max(ls.size, rs.size);
    const pageSize = Math.max(
      4096,
      Math.min(SLICE_CHUNK_BYTES, Math.floor(options?.pageSize ?? HEX_SCAN_DEFAULT_PAGE_BYTES)),
    );
    const maxCap = Math.max(
      pageSize,
      Math.floor(options?.maxScanBytes ?? HEX_SCAN_DEFAULT_MAX_BYTES),
    );
    const scanLimit = Math.min(maxSize, maxCap);

    let diffBytes = 0;
    const diffRanges: HexDiffRange[] = [];
    let truncatedRanges = false;
    let start: number | null = null;
    const pushRange = (s: number, len: number) => {
      if (diffRanges.length < MAX_HEX_DIFF_RANGES) diffRanges.push({ startOffset: s, length: len });
      else truncatedRanges = true;
    };

    let scannedBytes = 0;
    for (let base = 0; base < scanLimit; base += pageSize) {
      checkCancelled();
      const len = Math.min(pageSize, scanLimit - base);
      const [lb, rb] = await Promise.all([
        base < ls.size ? ls.read(base, len) : Promise.resolve(new Uint8Array()),
        base < rs.size ? rs.read(base, len) : Promise.resolve(new Uint8Array()),
      ]);
      checkCancelled();

      // Fast-path block equality check
      let blockEqual = lb.length === len && rb.length === len;
      if (blockEqual) {
        for (let k = 0; k < len; k++) {
          if (lb[k] !== rb[k]) {
            blockEqual = false;
            break;
          }
        }
      }
      if (blockEqual) {
        if (start !== null) {
          pushRange(start, base - start);
          start = null;
        }
      } else {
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
      scannedBytes = base + len;
      if (options?.onProgress) {
        try {
          options.onProgress(scannedBytes, maxSize);
        } catch {
          // ignore consumer callback error
        }
      }
    }
    if (start !== null) pushRange(start, scannedBytes - start);
    const hitCap = scannedBytes < maxSize;
    const truncated = truncatedRanges || hitCap;
    return {
      leftSize: ls.size,
      rightSize: rs.size,
      maxSize,
      diffBytes,
      diffRanges,
      truncatedRanges: truncated,
      regions: diffRanges,
      truncated,
      scannedBytes,
      totalBytes: maxSize,
    };
  } finally {
    job.cleanup();
  }
}

class HexSlidingWindowWeb {
  private buf = new Uint8Array(0);
  private base = 0;
  readonly limit: number;
  private readonly chunkBytes: number;
  private readonly src: ByteSourceWeb;

  constructor(src: ByteSourceWeb, limit: number, chunkBytes: number) {
    this.src = src;
    this.limit = Math.min(src.size, limit);
    this.chunkBytes = chunkBytes;
  }

  async ensure(pos: number, need: number): Promise<void> {
    const wantEnd = Math.min(this.limit, pos + need);
    const haveEnd = this.base + this.buf.length;
    if (pos < this.base || pos >= haveEnd) {
      this.buf = new Uint8Array(0);
      this.base = pos;
    } else if (pos - this.base > this.chunkBytes) {
      this.buf = this.buf.slice(pos - this.base);
      this.base = pos;
    }
    const curEnd = this.base + this.buf.length;
    if (curEnd < wantEnd) {
      const readLen = Math.min(this.limit - curEnd, Math.max(wantEnd - curEnd, this.chunkBytes));
      if (readLen > 0) {
        const chunk = await this.src.read(curEnd, readLen);
        if (chunk.length > 0) {
          const next = new Uint8Array(this.buf.length + chunk.length);
          next.set(this.buf, 0);
          next.set(chunk, this.buf.length);
          this.buf = next;
        }
      }
    }
  }

  availableFrom(pos: number): number {
    if (pos < this.base) return 0;
    return Math.max(0, this.base + this.buf.length - pos);
  }

  slice(pos: number, len: number): Uint8Array | null {
    if (pos < this.base || pos + len > this.base + this.buf.length) return null;
    const off = pos - this.base;
    return this.buf.subarray(off, off + len);
  }
}

function bytesKeyFromSlice(slice: Uint8Array): string {
  // Fast binary string key for O(window) resync hash lookups
  let s = '';
  for (let i = 0; i < slice.length; i++) s += String.fromCharCode(slice[i]);
  return s;
}

function findResyncWeb(
  lw: HexSlidingWindowWeb,
  rw: HexSlidingWindowWeb,
  i: number,
  j: number,
  win: number,
  m: number,
): [number, number] | null {
  const index = new Map<string, [number, number | null]>();
  for (let b = 0; b <= win; b++) {
    const gram = rw.slice(j + b, m);
    if (!gram) break;
    const key = bytesKeyFromSlice(gram);
    const existing = index.get(key);
    if (!existing) {
      index.set(key, [b, null]);
    } else if (existing[0] === 0 && existing[1] === null) {
      existing[1] = b;
    }
  }
  if (index.size === 0) return null;
  let bestA = -1;
  let bestB = -1;
  let bestCost = Infinity;
  for (let a = 0; a <= win; a++) {
    if (a > bestCost) break;
    const gram = lw.slice(i + a, m);
    if (!gram) break;
    const hit = index.get(bytesKeyFromSlice(gram));
    if (!hit) continue;
    const b = a === 0 && hit[0] === 0 ? hit[1] : hit[0];
    if (b === null) continue;
    const cost = a + b;
    if (cost < bestCost || (cost === bestCost && Math.abs(a - b) < Math.abs(bestA - bestB))) {
      bestA = a;
      bestB = b;
      bestCost = cost;
    }
  }
  return bestA >= 0 ? [bestA, bestB] : null;
}

function pushAlignedSegmentWeb(
  out: HexAlignSegment[],
  kind: HexSegmentKind,
  lo: number,
  ll: number,
  ro: number,
  rl: number,
): void {
  if (ll === 0 && rl === 0) return;
  const normKind: HexSegmentKind =
    kind === 'replace' && ll === 0 ? 'insert' : kind === 'replace' && rl === 0 ? 'delete' : kind;
  const last = out[out.length - 1];
  if (
    last &&
    last.kind === normKind &&
    last.leftOffset + last.leftLen === lo &&
    last.rightOffset + last.rightLen === ro
  ) {
    last.leftLen += ll;
    last.rightLen += rl;
    return;
  }
  out.push({ kind: normKind, leftOffset: lo, leftLen: ll, rightOffset: ro, rightLen: rl });
}

function coalesceAlignedNoiseWeb(segs: HexAlignSegment[], minLen: number): HexAlignSegment[] {
  const n = segs.length;
  const out: HexAlignSegment[] = [];
  for (let idx = 0; idx < n; idx++) {
    const s = segs[idx];
    const isNoise =
      s.kind === 'equal' &&
      s.leftLen < minLen &&
      idx > 0 &&
      idx + 1 < n &&
      segs[idx - 1].kind !== 'equal' &&
      segs[idx + 1].kind !== 'equal';
    if (isNoise || s.kind !== 'equal') {
      const last = out[out.length - 1];
      if (last && last.kind !== 'equal') {
        last.leftLen += s.leftLen;
        last.rightLen += s.rightLen;
        last.kind = last.leftLen === 0 ? 'insert' : last.rightLen === 0 ? 'delete' : 'replace';
        continue;
      }
      out.push({ ...s, kind: isNoise ? 'replace' : s.kind });
    } else {
      out.push({ ...s });
    }
  }
  return out;
}

/**
 * Full streaming multi-page insertion/deletion resynchronizing hex diff engine (256 KB sliding
 * windows up to a safe 16 MB browser cap, matching native aligned scan semantics).
 */
export async function scanHexAlignedWeb(
  leftPath: string,
  rightPath: string,
  options?: HexAlignedScanOptions,
): Promise<HexAlignedScanExtended> {
  const job = registerScanJobWeb(options?.jobId, options?.signal);
  const checkCancelled = () => {
    if (job.signal.aborted || harmonyIsScanCancelled()) {
      throw createAbortError();
    }
  };
  try {
    checkCancelled();
    const [ls, rs] = await Promise.all([
      openByteSourceWeb(leftPath, true),
      openByteSourceWeb(rightPath, true),
    ]);
    checkCancelled();
    const pageSize = Math.max(
      16 * 1024,
      Math.min(SLICE_CHUNK_BYTES, Math.floor(options?.pageSize ?? HEX_SCAN_DEFAULT_PAGE_BYTES)),
    );
    const maxCap = Math.max(
      pageSize,
      Math.floor(options?.maxScanBytes ?? HEX_SCAN_DEFAULT_MAX_BYTES),
    );
    const win = Math.max(16, Math.min(HEX_ALIGN_MAX_WINDOW, Math.floor(options?.window ?? 1024)));
    const m = Math.max(2, Math.min(256, Math.floor(options?.minMatch ?? 8)));
    const totalBytes = Math.max(ls.size, rs.size);

    const lw = new HexSlidingWindowWeb(ls, maxCap, pageSize);
    const rw = new HexSlidingWindowWeb(rs, maxCap, pageSize);

    const segs: HexAlignSegment[] = [];
    let resyncPoints = 0;
    let truncated = ls.size > maxCap || rs.size > maxCap;
    let i = 0;
    let j = 0;
    let lastProgress = 0;

    while (i < lw.limit && j < rw.limit) {
      checkCancelled();
      if (segs.length >= HEX_ALIGN_MAX_SEGMENTS) {
        truncated = true;
        break;
      }
      await Promise.all([lw.ensure(i, pageSize), rw.ensure(j, pageSize)]);
      const startI = i;
      const startJ = j;
      while (i < lw.limit && j < rw.limit) {
        let avail = Math.min(lw.availableFrom(i), rw.availableFrom(j));
        if (avail === 0) {
          checkCancelled();
          await Promise.all([lw.ensure(i, pageSize), rw.ensure(j, pageSize)]);
          avail = Math.min(lw.availableFrom(i), rw.availableFrom(j));
          if (avail === 0) break;
        }
        const lSlice = lw.slice(i, avail)!;
        const rSlice = rw.slice(j, avail)!;
        let k = 0;
        while (k < avail && lSlice[k] === rSlice[k]) k++;
        i += k;
        j += k;
        if (k < avail) break;
      }
      pushAlignedSegmentWeb(segs, 'equal', startI, i - startI, startJ, j - startJ);

      if (options?.onProgress && Math.max(i, j) - lastProgress >= pageSize) {
        lastProgress = Math.max(i, j);
        try {
          options.onProgress(lastProgress, totalBytes);
        } catch {
          // ignore
        }
      }

      if (i >= lw.limit || j >= rw.limit) break;

      await Promise.all([lw.ensure(i, win + m + 1), rw.ensure(j, win + m + 1)]);
      const hit = findResyncWeb(lw, rw, i, j, win, m);
      if (hit) {
        const [a, b] = hit;
        pushAlignedSegmentWeb(segs, 'replace', i, a, j, b);
        resyncPoints++;
        i += a;
        j += b;
      } else {
        const step = Math.max(1, Math.min(win, lw.limit - i, rw.limit - j));
        pushAlignedSegmentWeb(segs, 'replace', i, step, j, step);
        i += step;
        j += step;
      }
    }

    const scannedBytes = Math.max(i, j);
    if (truncated) {
      pushAlignedSegmentWeb(segs, 'replace', i, ls.size - i, j, rs.size - j);
    } else {
      pushAlignedSegmentWeb(segs, 'delete', i, ls.size - i, j, 0);
      pushAlignedSegmentWeb(segs, 'insert', i, 0, j, rs.size - j);
    }

    const merged = coalesceAlignedNoiseWeb(segs, m);
    let diffSegments = 0;
    let leftDiffBytes = 0;
    let rightDiffBytes = 0;
    for (const s of merged) {
      if (s.kind !== 'equal') {
        diffSegments++;
        leftDiffBytes += s.leftLen;
        rightDiffBytes += s.rightLen;
      }
    }
    if (options?.onProgress) {
      try {
        options.onProgress(Math.min(totalBytes, Math.max(scannedBytes, Math.min(totalBytes, maxCap))), totalBytes);
      } catch {
        // ignore
      }
    }
    return {
      leftSize: ls.size,
      rightSize: rs.size,
      segments: merged,
      regions: merged,
      diffSegments,
      leftDiffBytes,
      rightDiffBytes,
      resyncPoints,
      truncated,
      scannedBytes: Math.min(totalBytes, Math.max(scannedBytes, truncated ? maxCap : totalBytes)),
      totalBytes,
    };
  } finally {
    job.cleanup();
  }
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

// ---------- Hex Find & Replace + Diff-Only Fold View (B13) ----------

export type HexSearchModeWeb = 'hex' | 'ascii' | 'utf8';

export interface HexReplaceReportWeb {
  replacedCount: number;
  firstOffset: number | null;
  oldSize: number;
  newSize: number;
  sha256: string;
}

export interface HexDiffOnlyRowWeb {
  offset: number;
  leftBytes: number[];
  rightBytes: number[];
  hasDiff: boolean;
  skippedEqualRows: number;
  gapStartOffset: number;
}

export interface HexDiffOnlyPageWeb {
  bytesPerRow: number;
  contextRows: number;
  pageIndex: number;
  maxRowsPerPage: number;
  leftSize: number;
  rightSize: number;
  scannedBytes: number;
  truncatedScan: boolean;
  totalDiffRows: number;
  totalVisibleRows: number;
  totalPages: number;
  trailingSkippedEqualRows: number;
  trailingGapStartOffset: number;
  rows: HexDiffOnlyRowWeb[];
}

/**
 * Parses a hex string (e.g. `"4D 5A 90"`, `"4d5a90"`, `"0x4D, 0x5A"`), ASCII/UTF-8 text,
 * `number[]`, or `Uint8Array` into raw bytes.
 */
export function parseHexPatternWeb(
  pattern: string | number[] | Uint8Array,
  mode: HexSearchModeWeb = 'hex',
): Uint8Array {
  if (pattern instanceof Uint8Array) return new Uint8Array(pattern);
  if (Array.isArray(pattern)) return Uint8Array.from(pattern, (b) => Number(b) & 0xff);
  const raw = typeof pattern === 'string' ? pattern : '';
  if (mode === 'ascii' || mode === 'utf8') {
    return encUtf8(raw);
  }
  const stripped = raw.replace(/0x/gi, '').replace(/[\s,:-]+/g, '');
  if (stripped.length === 0) return new Uint8Array();
  if (stripped.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(stripped)) {
    throw new Error('无效的十六进制字节序列 / Invalid hex byte sequence');
  }
  const out = new Uint8Array(stripped.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = Number.parseInt(stripped.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

/** Pure in-memory byte search-and-replace supporting both equal and unequal replacement lengths. */
export function findAndReplaceHexBytesWeb(
  orig: Uint8Array,
  findBytes: Uint8Array,
  replaceBytes: Uint8Array,
  replaceAll = true,
  maxReplacements = 10_000,
): { bytes: Uint8Array; replacedCount: number; firstOffset: number | null } {
  if (findBytes.length === 0) {
    throw new Error('查找模式不能为空 / Find pattern cannot be empty');
  }
  const cap = replaceAll ? Math.max(1, Math.min(1_000_000, Math.floor(maxReplacements) || 10_000)) : 1;
  const matchOffsets: number[] = [];
  const first = findBytes[0];
  let pos = 0;

  while (pos + findBytes.length <= orig.length && matchOffsets.length < cap) {
    const idx = orig.indexOf(first, pos);
    if (idx < 0 || idx + findBytes.length > orig.length) break;
    let matched = true;
    for (let j = 1; j < findBytes.length; j++) {
      if (orig[idx + j] !== findBytes[j]) {
        matched = false;
        break;
      }
    }
    if (matched) {
      matchOffsets.push(idx);
      pos = idx + findBytes.length;
    } else {
      pos = idx + 1;
    }
  }

  if (matchOffsets.length === 0) {
    return { bytes: new Uint8Array(orig), replacedCount: 0, firstOffset: null };
  }

  const newSize = orig.length + matchOffsets.length * (replaceBytes.length - findBytes.length);
  const out = new Uint8Array(newSize);
  let srcCursor = 0;
  let dstCursor = 0;

  for (let i = 0; i < matchOffsets.length; i++) {
    const mOff = matchOffsets[i];
    if (mOff > srcCursor) {
      out.set(orig.subarray(srcCursor, mOff), dstCursor);
      dstCursor += mOff - srcCursor;
    }
    if (replaceBytes.length > 0) {
      out.set(replaceBytes, dstCursor);
      dstCursor += replaceBytes.length;
    }
    srcCursor = mOff + findBytes.length;
  }
  if (srcCursor < orig.length) {
    out.set(orig.subarray(srcCursor), dstCursor);
  }

  return {
    bytes: out,
    replacedCount: matchOffsets.length,
    firstOffset: matchOffsets[0],
  };
}

/**
 * Finds and replaces hex or UTF-8/ASCII byte patterns in a file (B13).
 * Uses fast in-place patching when pattern lengths match on HarmonyOS, and full atomic rewrite
 * when lengths differ.
 */
export async function findAndReplaceHexWeb(
  path: string,
  findPattern: string | number[] | Uint8Array,
  replacePattern: string | number[] | Uint8Array,
  options?: {
    mode?: HexSearchModeWeb;
    replaceAll?: boolean;
    maxReplacements?: number;
  },
): Promise<HexReplaceReportWeb> {
  if (path.startsWith('git::') || path.includes('!/')) {
    throw new Error(
      '无法直接修改只读虚拟路径（Git 历史版本或压缩包条目） / Cannot modify a read-only virtual path',
    );
  }
  const mode: HexSearchModeWeb = options?.mode ?? 'hex';
  const replaceAll = options?.replaceAll !== undefined ? Boolean(options.replaceAll) : true;
  const maxReplacements = options?.maxReplacements ?? 10_000;

  const findBytes = parseHexPatternWeb(findPattern, mode);
  if (findBytes.length === 0) {
    throw new Error('查找模式不能为空 / Find pattern cannot be empty');
  }
  const replaceBytes = parseHexPatternWeb(replacePattern, mode);

  const orig = await readRawBytesWeb(path);
  const res = findAndReplaceHexBytesWeb(orig, findBytes, replaceBytes, replaceAll, maxReplacements);

  if (res.replacedCount > 0) {
    if (findBytes.length === replaceBytes.length) {
      const patches: HexBytePatch[] = [];
      for (let i = 0; i < res.bytes.length; i++) {
        if (res.bytes[i] !== orig[i]) {
          patches.push({ offset: i, value: res.bytes[i] });
        }
      }
      if (patches.length > 0) {
        await patchHexFileWeb(path, patches);
      }
    } else {
      await writeRawBytesWeb(path, res.bytes);
    }
  }

  const sha256 = await sha256BytesWeb(res.bytes);
  return {
    replacedCount: res.replacedCount,
    firstOffset: res.firstOffset,
    oldSize: orig.length,
    newSize: res.bytes.length,
    sha256,
  };
}

/**
 * Streams both binary files and returns only rows containing differences plus `contextRows`
 * (0..=8) before/after, inserting collapsed-gap metadata between non-adjacent diff regions (B13).
 */
export async function readHexDiffOnlyPageWeb(
  leftPath: string,
  rightPath: string,
  bytesPerRow = 16,
  contextRows = 2,
  pageIndex = 0,
  maxRowsPerPage = 256,
  maxScanBytes = HEX_SCAN_DEFAULT_MAX_BYTES,
): Promise<HexDiffOnlyPageWeb> {
  const bpr = Math.max(1, Math.min(64, Math.floor(Number(bytesPerRow) || 16)));
  const ctx = Math.max(0, Math.min(8, Math.floor(Number(contextRows) || 0)));
  const perPage = Math.max(1, Math.min(2048, Math.floor(Number(maxRowsPerPage) || 256)));
  const scanCap = Math.max(bpr, Math.min(64 * 1024 * 1024, Math.floor(Number(maxScanBytes) || HEX_SCAN_DEFAULT_MAX_BYTES)));

  const [ls, rs] = await Promise.all([
    leftPath ? openByteSourceWeb(leftPath, true) : Promise.resolve({ size: 0, read: async () => new Uint8Array() }),
    rightPath ? openByteSourceWeb(rightPath, true) : Promise.resolve({ size: 0, read: async () => new Uint8Array() }),
  ]);

  const maxSize = Math.max(ls.size, rs.size);
  const scanLimit = Math.min(maxSize, scanCap);
  const truncated = scanLimit < maxSize;
  const totalScannedRows = Math.ceil(scanLimit / bpr);
  const diffRowSet = new Set<number>();

  // Chunk size aligned cleanly to multiples of `bpr`
  const rowsPerChunk = Math.max(1, Math.floor(HEX_SCAN_DEFAULT_PAGE_BYTES / bpr));
  const chunkBytes = rowsPerChunk * bpr;

  for (let base = 0; base < scanLimit; base += chunkBytes) {
    const len = Math.min(chunkBytes, scanLimit - base);
    const [lb, rb] = await Promise.all([
      base < ls.size ? ls.read(base, len) : Promise.resolve(new Uint8Array()),
      base < rs.size ? rs.read(base, len) : Promise.resolve(new Uint8Array()),
    ]);
    const rowsInChunk = Math.ceil(len / bpr);
    for (let r = 0; r < rowsInChunk; r++) {
      const rowOffInChunk = r * bpr;
      const rowAbsOff = base + rowOffInChunk;
      const rowLen = Math.min(bpr, scanLimit - rowAbsOff);
      let rowDiffers = false;
      for (let k = 0; k < rowLen; k++) {
        const lVal = rowOffInChunk + k < lb.length ? lb[rowOffInChunk + k] : -1;
        const rVal = rowOffInChunk + k < rb.length ? rb[rowOffInChunk + k] : -1;
        if (lVal !== rVal) {
          rowDiffers = true;
          break;
        }
      }
      if (rowDiffers) {
        diffRowSet.add(Math.floor(rowAbsOff / bpr));
      }
    }
  }

  // Merge ±contextRows windows cleanly
  const sortedDiffRows = Array.from(diffRowSet).sort((a, b) => a - b);
  const windows: Array<[number, number]> = [];
  for (const rIdx of sortedDiffRows) {
    const startR = Math.max(0, rIdx - ctx);
    const endR = Math.min(totalScannedRows - 1, rIdx + ctx);
    if (windows.length > 0 && startR <= windows[windows.length - 1][1] + 1) {
      windows[windows.length - 1][1] = Math.max(windows[windows.length - 1][1], endR);
    } else {
      windows.push([startR, endR]);
    }
  }

  // Flatten included row descriptors with collapsed-gap metadata
  interface PlannedRow {
    rowIdx: number;
    hasDiff: boolean;
    skippedEqualRows: number;
    gapStartOffset: number;
  }
  const planned: PlannedRow[] = [];
  let prevIncludedRow = -1;
  for (const [wStart, wEnd] of windows) {
    for (let rIdx = wStart; rIdx <= wEnd; rIdx++) {
      const skipped = prevIncludedRow < 0 ? rIdx : rIdx - prevIncludedRow - 1;
      planned.push({
        rowIdx: rIdx,
        hasDiff: diffRowSet.has(rIdx),
        skippedEqualRows: skipped > 0 ? skipped : 0,
        gapStartOffset: skipped > 0 ? (prevIncludedRow + 1) * bpr : 0,
      });
      prevIncludedRow = rIdx;
    }
  }

  const totalVisibleRows = planned.length;
  const totalPages = Math.max(1, Math.ceil(totalVisibleRows / perPage));
  const clampedPage = Math.max(0, Math.min(Math.floor(Number(pageIndex) || 0), totalPages - 1));
  const slice = planned.slice(clampedPage * perPage, (clampedPage + 1) * perPage);

  const lastVisibleRow = planned.length > 0 ? planned[planned.length - 1].rowIdx : -1;
  const trailingSkippedEqualRows =
    totalScannedRows > lastVisibleRow + 1 ? totalScannedRows - (lastVisibleRow + 1) : 0;
  const trailingGapStartOffset =
    trailingSkippedEqualRows > 0 ? (lastVisibleRow + 1) * bpr : 0;

  const rows: HexDiffOnlyRowWeb[] = [];
  for (const item of slice) {
    const offset = item.rowIdx * bpr;
    const [lb, rb] = await Promise.all([
      offset < ls.size ? ls.read(offset, bpr) : Promise.resolve(new Uint8Array()),
      offset < rs.size ? rs.read(offset, bpr) : Promise.resolve(new Uint8Array()),
    ]);
    rows.push({
      offset,
      leftBytes: Array.from(lb),
      rightBytes: Array.from(rb),
      hasDiff: item.hasDiff,
      skippedEqualRows: item.skippedEqualRows,
      gapStartOffset: item.gapStartOffset,
    });
  }

  return {
    bytesPerRow: bpr,
    contextRows: ctx,
    pageIndex: clampedPage,
    maxRowsPerPage: perPage,
    leftSize: ls.size,
    rightSize: rs.size,
    scannedBytes: scanLimit,
    truncatedScan: truncated,
    totalDiffRows: diffRowSet.size,
    totalVisibleRows,
    totalPages,
    trailingSkippedEqualRows,
    trailingGapStartOffset,
    rows,
  };
}

// ---------- Picture Compare Engine (Canvas 2D Pixel Diff + Replaced Color Pairs, B14) ----------

export interface ColorReplacementPairWeb {
  leftHex: string;
  rightHex: string;
  tolerance: number;
}

export interface ImageCompareExtraOptionsWeb {
  replacedColors?: ColorReplacementPairWeb[];
}

export interface RgbaDiffBufferResultWeb {
  width: number;
  height: number;
  diffRgba: Uint8ClampedArray;
  totalPixels: number;
  mismatchedPixels: number;
  ignoredReplacedPixels: number;
  mismatchPercent: number;
  maxChannelDelta: number;
  identical: boolean;
  sameDimensions: boolean;
  diffBbox: DiffBoundingBox | null;
  ssim: number;
  psnrDb: number | null;
}

/** Parses `#RGB`, `#RRGGBB`, or `#RRGGBBAA` (with or without leading `#`) into `[r, g, b]`. */
export function parseHexColorWeb(hex: string): [number, number, number] | null {
  const clean = (hex ?? '').trim().replace(/^#/, '');
  if (/^[0-9a-fA-F]{3}$/.test(clean)) {
    const r = Number.parseInt(clean[0] + clean[0], 16);
    const g = Number.parseInt(clean[1] + clean[1], 16);
    const b = Number.parseInt(clean[2] + clean[2], 16);
    return [r, g, b];
  }
  if (/^[0-9a-fA-F]{6}(?:[0-9a-fA-F]{2})?$/.test(clean)) {
    const r = Number.parseInt(clean.slice(0, 2), 16);
    const g = Number.parseInt(clean.slice(2, 4), 16);
    const b = Number.parseInt(clean.slice(4, 6), 16);
    return [r, g, b];
  }
  return null;
}

/**
 * Pure pixel-buffer comparator supporting per-channel tolerance, alpha ignoring, and
 * `replacedColors` pairs (B14) — works headlessly in Node.js tests as well as Canvas 2D.
 */
export function compareRgbaBuffersWeb(
  leftRgba: Uint8ClampedArray | Uint8Array,
  leftW: number,
  leftH: number,
  rightRgba: Uint8ClampedArray | Uint8Array,
  rightW: number,
  rightH: number,
  options: {
    tolerance: number;
    ignoreAlpha: boolean;
    replacedColors?: ColorReplacementPairWeb[];
  },
): RgbaDiffBufferResultWeb {
  const outW = Math.max(leftW, rightW, 1);
  const outH = Math.max(leftH, rightH, 1);
  const out = new Uint8ClampedArray(outW * outH * 4);
  const tolerance = Math.max(0, Math.min(255, Number(options.tolerance) || 0));
  const ignoreAlpha = Boolean(options.ignoreAlpha);

  interface ParsedColorPair {
    lr: number;
    lg: number;
    lb: number;
    rr: number;
    rg: number;
    rb: number;
    tol: number;
  }
  const colorPairs: ParsedColorPair[] = [];
  for (const pair of options.replacedColors ?? []) {
    if (!pair) continue;
    const lc = parseHexColorWeb(pair.leftHex);
    const rc = parseHexColorWeb(pair.rightHex);
    if (!lc || !rc) continue;
    colorPairs.push({
      lr: lc[0],
      lg: lc[1],
      lb: lc[2],
      rr: rc[0],
      rg: rc[1],
      rb: rc[2],
      tol: Math.max(0, Math.min(255, Math.floor(Number(pair.tolerance) || 0))),
    });
  }

  let mismatched = 0;
  let ignoredReplacedPixels = 0;
  let maxDelta = 0;
  let minX = outW;
  let minY = outH;
  let maxX = -1;
  let maxY = -1;

  for (let y = 0; y < outH; y++) {
    for (let x = 0; x < outW; x++) {
      const di = (y * outW + x) * 4;
      const inL = x < leftW && y < leftH;
      const inR = x < rightW && y < rightH;
      if (inL && inR) {
        const li = (y * leftW + x) * 4;
        const ri = (y * rightW + x) * 4;
        const lr = leftRgba[li];
        const lg = leftRgba[li + 1];
        const lb = leftRgba[li + 2];
        const la = leftRgba[li + 3];
        const rr = rightRgba[ri];
        const rg = rightRgba[ri + 1];
        const rb = rightRgba[ri + 2];
        const ra = rightRgba[ri + 3];

        const dr = Math.abs(lr - rr);
        const dg = Math.abs(lg - rg);
        const db = Math.abs(lb - rb);
        const da = ignoreAlpha ? 0 : Math.abs(la - ra);
        const delta = Math.max(dr, dg, db, da);

        let ignoredByColorPair = false;
        if (delta > tolerance && colorPairs.length > 0) {
          for (let p = 0; p < colorPairs.length; p++) {
            const cp = colorPairs[p];
            const lDist = Math.max(Math.abs(lr - cp.lr), Math.abs(lg - cp.lg), Math.abs(lb - cp.lb));
            if (lDist > cp.tol) continue;
            const rDist = Math.max(Math.abs(rr - cp.rr), Math.abs(rg - cp.rg), Math.abs(rb - cp.rb));
            if (rDist <= cp.tol && (ignoreAlpha || da <= cp.tol)) {
              ignoredByColorPair = true;
              break;
            }
          }
        }

        if (ignoredByColorPair) {
          ignoredReplacedPixels++;
          const lum = (lr * 77 + lg * 150 + lb * 29) >> 8;
          const m = Math.min(255, Math.floor(lum / 2) + 24);
          out[di] = m;
          out[di + 1] = m;
          out[di + 2] = m;
          out[di + 3] = 255;
        } else if (delta > tolerance) {
          if (delta > maxDelta) maxDelta = delta;
          mismatched++;
          if (x < minX) minX = x;
          if (y < minY) minY = y;
          if (x > maxX) maxX = x;
          if (y > maxY) maxY = y;
          out[di] = Math.min(255, 160 + Math.round((delta * 95) / 255));
          out[di + 1] = 36;
          out[di + 2] = 56;
          out[di + 3] = 255;
        } else {
          if (delta > maxDelta) maxDelta = delta;
          const lum = (lr * 77 + lg * 150 + lb * 29) >> 8;
          const m = Math.min(255, Math.floor(lum / 2) + 24);
          out[di] = m;
          out[di + 1] = m;
          out[di + 2] = m;
          out[di + 3] = 255;
        }
      } else if (!inL && !inR) {
        out[di] = 0;
        out[di + 1] = 0;
        out[di + 2] = 0;
        out[di + 3] = 0;
      } else {
        mismatched++;
        maxDelta = 255;
        if (x < minX) minX = x;
        if (y < minY) minY = y;
        if (x > maxX) maxX = x;
        if (y > maxY) maxY = y;
        out[di] = 56;
        out[di + 1] = 189;
        out[di + 2] = 248;
        out[di + 3] = 255;
      }
    }
  }

  const totalPixels = outW * outH;
  const sameDimensions = leftW === rightW && leftH === rightH;
  const diffBbox: DiffBoundingBox | null =
    mismatched > 0 && maxX >= minX && maxY >= minY
      ? { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1, pixelCount: mismatched }
      : null;

  const overlapW = Math.min(leftW, rightW);
  const overlapH = Math.min(leftH, rightH);
  let ssim = 0;
  let psnrDb: number | null = null;
  if (overlapW > 0 && overlapH > 0) {
    if (leftW === overlapW && rightW === overlapW && leftH === overlapH && rightH === overlapH) {
      const q = computeImageSsimPsnrWeb(leftRgba, rightRgba, overlapW, overlapH);
      ssim = q.ssim;
      psnrDb = q.psnrDb;
    } else {
      const lSub = new Uint8ClampedArray(overlapW * overlapH * 4);
      const rSub = new Uint8ClampedArray(overlapW * overlapH * 4);
      for (let y = 0; y < overlapH; y++) {
        const dstRow = y * overlapW * 4;
        const lRow = y * leftW * 4;
        const rRow = y * rightW * 4;
        lSub.set(leftRgba.subarray(lRow, lRow + overlapW * 4), dstRow);
        rSub.set(rightRgba.subarray(rRow, rRow + overlapW * 4), dstRow);
      }
      const q = computeImageSsimPsnrWeb(lSub, rSub, overlapW, overlapH);
      ssim = q.ssim;
      psnrDb = q.psnrDb;
    }
  }

  return {
    width: outW,
    height: outH,
    diffRgba: out,
    totalPixels,
    mismatchedPixels: mismatched,
    ignoredReplacedPixels,
    mismatchPercent: totalPixels === 0 ? 0 : (mismatched / totalPixels) * 100,
    maxChannelDelta: maxDelta,
    identical: sameDimensions && mismatched === 0,
    sameDimensions,
    diffBbox,
    ssim,
    psnrDb,
  };
}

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
  extraOptions?: ColorReplacementPairWeb[] | ImageCompareExtraOptionsWeb,
): Promise<
  ImageCompareResult & {
    stats: ImageCompareResult['stats'] & {
      ignoredReplacedPixels?: number;
      ssim?: number;
      psnrDb?: number | null;
    };
  }
> {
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

  const replacedColors = Array.isArray(extraOptions)
    ? extraOptions
    : extraOptions?.replacedColors;
  const diffRes = compareRgbaBuffersWeb(
    lData.data,
    lImg.naturalWidth,
    lImg.naturalHeight,
    rData.data,
    rImg.naturalWidth,
    rImg.naturalHeight,
    { tolerance, ignoreAlpha, replacedColors },
  );

  const out = dCtx.createImageData(outW, outH);
  out.data.set(diffRes.diffRgba);
  dCtx.putImageData(out, 0, 0);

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
      totalPixels: diffRes.totalPixels,
      mismatchedPixels: diffRes.mismatchedPixels,
      mismatchPercent: diffRes.mismatchPercent,
      maxChannelDelta: diffRes.maxChannelDelta,
      identical: diffRes.identical,
      sameDimensions: diffRes.sameDimensions,
      diffBbox: diffRes.diffBbox,
      ignoredReplacedPixels: diffRes.ignoredReplacedPixels,
      ssim: diffRes.ssim,
      psnrDb: diffRes.psnrDb,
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

// ============================================================================
// Pure-TS Executable & Audio Metadata Parser (`compareFileInfoWeb`)
// ============================================================================

const MAX_FILE_INFO_PREFIX_BYTES = 8 * 1024 * 1024;
const MAX_STRUCTURE_PREFIX_BYTES = 2 * 1024 * 1024;

function u16LE(b: Uint8Array, off: number): number | null {
  if (off < 0 || off + 2 > b.length) return null;
  return b[off] | (b[off + 1] << 8);
}

function u32LE(b: Uint8Array, off: number): number | null {
  if (off < 0 || off + 4 > b.length) return null;
  return (b[off] | (b[off + 1] << 8) | (b[off + 2] << 16) | (b[off + 3] << 24)) >>> 0;
}

function u16BE(b: Uint8Array, off: number): number | null {
  if (off < 0 || off + 2 > b.length) return null;
  return (b[off] << 8) | b[off + 1];
}

function u32BE(b: Uint8Array, off: number): number | null {
  if (off < 0 || off + 4 > b.length) return null;
  return ((b[off] << 24) | (b[off + 1] << 16) | (b[off + 2] << 8) | b[off + 3]) >>> 0;
}

function u64LE(b: Uint8Array, off: number): number | null {
  const lo = u32LE(b, off);
  const hi = u32LE(b, off + 4);
  if (lo === null || hi === null) return null;
  return lo + hi * 0x100000000;
}

function u64BE(b: Uint8Array, off: number): number | null {
  const hi = u32BE(b, off);
  const lo = u32BE(b, off + 4);
  if (hi === null || lo === null) return null;
  return hi * 0x100000000 + lo;
}

function asciiAt(b: Uint8Array, off: number, len: number): string {
  if (off < 0 || off + len > b.length) return '';
  let s = '';
  for (let i = 0; i < len; i++) s += String.fromCharCode(b[off + i]);
  return s;
}

function matchAscii(b: Uint8Array, off: number, expected: string): boolean {
  if (off < 0 || off + expected.length > b.length) return false;
  for (let i = 0; i < expected.length; i++) {
    if (b[off + i] !== expected.charCodeAt(i)) return false;
  }
  return true;
}

function findBytesPattern(
  hay: Uint8Array,
  needle: Uint8Array,
  start = 0,
  end = hay.length,
): number {
  const limit = Math.min(hay.length, end) - needle.length;
  if (needle.length === 0 || limit < start) return -1;
  const first = needle[0];
  for (let i = start; i <= limit; i++) {
    if (hay[i] !== first) continue;
    let ok = true;
    for (let j = 1; j < needle.length; j++) {
      if (hay[i + j] !== needle[j]) {
        ok = false;
        break;
      }
    }
    if (ok) return i;
  }
  return -1;
}

function cleanMetaValue(s: string): string {
  const t = s.split('\0').join('').trim();
  if (t.length > 240) return `${t.slice(0, 240)}…`;
  return t;
}

function hexPad(n: number, width: number): string {
  return (n >>> 0).toString(16).toUpperCase().padStart(width, '0');
}

function isPeBytes(data: Uint8Array): boolean {
  if (data.length < 64 || data[0] !== 0x4d || data[1] !== 0x5a) return false;
  const peOff = u32LE(data, 0x3c);
  if (peOff === null || peOff + 4 > data.length) return false;
  return (
    data[peOff] === 0x50 &&
    data[peOff + 1] === 0x45 &&
    data[peOff + 2] === 0x00 &&
    data[peOff + 3] === 0x00
  );
}

function findRsrcEntryWeb(
  data: Uint8Array,
  rsrcBase: number,
  dirOff: number,
  wantedId: number | null,
): number | null {
  const named = u16LE(data, dirOff + 12);
  const idCount = u16LE(data, dirOff + 14);
  if (named === null || idCount === null) return null;
  const total = Math.min(256, named + idCount);
  for (let idx = 0; idx < total; idx++) {
    const e = dirOff + 16 + idx * 8;
    const nameOrId = u32LE(data, e);
    const offVal = u32LE(data, e + 4);
    if (nameOrId === null || offVal === null) return null;
    if (wantedId !== null && nameOrId !== wantedId) continue;
    if ((offVal & 0x80000000) !== 0) {
      const sub = rsrcBase + (offVal & 0x7fffffff);
      if (sub + 16 <= data.length) return sub;
    }
  }
  return null;
}

function findRsrcLeafWeb(data: Uint8Array, rsrcBase: number, dirOff: number): number | null {
  const named = u16LE(data, dirOff + 12);
  const idCount = u16LE(data, dirOff + 14);
  if (named === null || idCount === null) return null;
  const total = Math.min(64, named + idCount);
  for (let idx = 0; idx < total; idx++) {
    const e = dirOff + 16 + idx * 8;
    const offVal = u32LE(data, e + 4);
    if (offVal === null) return null;
    if ((offVal & 0x80000000) === 0) {
      const leaf = rsrcBase + offVal;
      if (leaf + 16 <= data.length) return leaf;
    }
  }
  return null;
}

function findUtf16LeVersionStringWeb(blob: Uint8Array, key: string): string | null {
  const needle = new Uint8Array((key.length + 1) * 2);
  for (let i = 0; i < key.length; i++) {
    const code = key.charCodeAt(i);
    needle[i * 2] = code & 0xff;
    needle[i * 2 + 1] = (code >> 8) & 0xff;
  }
  const pos = findBytesPattern(blob, needle);
  if (pos < 0) return null;
  const valOff = (pos + needle.length + 3) & ~3;
  if (valOff + 2 > blob.length) return null;
  const chars: string[] = [];
  for (let cur = valOff; cur + 1 < blob.length && chars.length < 256; cur += 2) {
    const u = blob[cur] | (blob[cur + 1] << 8);
    if (u === 0) break;
    chars.push(String.fromCharCode(u));
  }
  return chars.length > 0 ? chars.join('') : null;
}

function parseVsVersionInfoWeb(blob: Uint8Array, fields: [string, string][]): void {
  const sigPos = findBytesPattern(blob, new Uint8Array([0xbd, 0x04, 0xef, 0xfe]));
  if (sigPos >= 0 && sigPos + 52 <= blob.length) {
    const fvMs = u32LE(blob, sigPos + 8) ?? 0;
    const fvLs = u32LE(blob, sigPos + 12) ?? 0;
    const pvMs = u32LE(blob, sigPos + 16) ?? 0;
    const pvLs = u32LE(blob, sigPos + 20) ?? 0;
    fields.push([
      'Fixed File Version',
      `${fvMs >>> 16}.${fvMs & 0xffff}.${fvLs >>> 16}.${fvLs & 0xffff}`,
    ]);
    fields.push([
      'Fixed Product Version',
      `${pvMs >>> 16}.${pvMs & 0xffff}.${pvLs >>> 16}.${pvLs & 0xffff}`,
    ]);
  }
  const KNOWN_KEYS = [
    'FileDescription',
    'FileVersion',
    'ProductName',
    'ProductVersion',
    'CompanyName',
    'LegalCopyright',
    'OriginalFilename',
    'InternalName',
    'Comments',
  ];
  for (const key of KNOWN_KEYS) {
    const val = findUtf16LeVersionStringWeb(blob, key);
    if (val) {
      const cleaned = cleanMetaValue(val);
      if (cleaned) fields.push([key, cleaned]);
    }
  }
}

function parsePeFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  const peOff = u32LE(data, 0x3c);
  if (peOff === null) return;
  const coff = peOff + 4;
  const machine = u16LE(data, coff);
  if (machine === null) return;
  const sections = u16LE(data, coff + 2) ?? 0;
  const timestamp = u32LE(data, coff + 4) ?? 0;
  const optSize = u16LE(data, coff + 16) ?? 0;
  const chars = u16LE(data, coff + 18) ?? 0;

  const archMap: Record<number, string> = {
    0x014c: 'x86 (32-bit)',
    0x8664: 'x64 (AMD64)',
    0xaa64: 'ARM64',
    0x01c4: 'ARM Thumb-2',
    0x6264: 'LoongArch64',
  };
  if (archMap[machine]) {
    fields.push(['Architecture', archMap[machine]]);
  } else {
    fields.push(['Machine', `0x${hexPad(machine, 4)}`]);
  }
  fields.push(['Image Type', (chars & 0x2000) !== 0 ? 'DLL / Shared Library' : 'Executable (EXE)']);
  fields.push(['Sections', String(sections)]);
  if (timestamp > 0) {
    fields.push(['COFF Timestamp', `0x${hexPad(timestamp, 8)} (${timestamp})`]);
  }

  const opt = coff + 20;
  let rsrcRva = 0;
  let rsrcSize = 0;
  if (optSize >= 24 && opt + optSize <= data.length) {
    const magic = u16LE(data, opt) ?? 0;
    fields.push([
      'PE Format',
      magic === 0x10b ? 'PE32' : magic === 0x20b ? 'PE32+ (64-bit)' : 'PE',
    ]);
    const lMaj = data[opt + 2] ?? 0;
    const lMin = data[opt + 3] ?? 0;
    fields.push(['Linker Version', `${lMaj}.${lMin}`]);

    const subsys = u16LE(data, opt + 68);
    if (subsys !== null) {
      const subsysMap: Record<number, string> = {
        1: 'Native / Driver',
        2: 'Windows GUI',
        3: 'Windows Console (CUI)',
        10: 'EFI Application',
      };
      fields.push(['Subsystem', subsysMap[subsys] ?? `0x${hexPad(subsys, 4)}`]);
    }

    const ddOff = magic === 0x20b ? opt + 112 : opt + 96;
    const numRva = (magic === 0x20b ? u32LE(data, opt + 108) : u32LE(data, opt + 92)) ?? 0;
    if (numRva > 2) {
      rsrcRva = u32LE(data, ddOff + 2 * 8) ?? 0;
      rsrcSize = u32LE(data, ddOff + 2 * 8 + 4) ?? 0;
    }
    if (numRva > 4) {
      const sigOff = u32LE(data, ddOff + 4 * 8) ?? 0;
      const sigSz = u32LE(data, ddOff + 4 * 8 + 4) ?? 0;
      fields.push([
        'Authenticode Signature',
        sigOff > 0 && sigSz > 0 ? `Present (${sigSz} B)` : 'None',
      ]);
    }
  }

  const secTable = opt + optSize;
  const secRows: Array<[number, number, number, number]> = [];
  for (let s = 0; s < Math.min(sections, 96); s++) {
    const off = secTable + s * 40;
    if (off + 40 > data.length) break;
    const virtSize = u32LE(data, off + 8) ?? 0;
    const virtAddr = u32LE(data, off + 12) ?? 0;
    const rawSize = u32LE(data, off + 16) ?? 0;
    const rawPtr = u32LE(data, off + 20) ?? 0;
    secRows.push([virtAddr, Math.max(virtSize, rawSize), rawPtr, rawSize]);
  }
  const rvaToOff = (rva: number): number | null => {
    for (const [va, vsz, rptr, rsz] of secRows) {
      if (rva >= va && rva < va + vsz) {
        const delta = rva - va;
        if (delta < rsz) return rptr + delta;
      }
    }
    return null;
  };
  if (rsrcRva > 0 && rsrcSize > 0) {
    const rsrcOff = rvaToOff(rsrcRva);
    if (rsrcOff !== null) {
      const typeSub = findRsrcEntryWeb(data, rsrcOff, rsrcOff, 16);
      const nameSub = typeSub !== null ? findRsrcEntryWeb(data, rsrcOff, typeSub, null) : null;
      const leaf = nameSub !== null ? findRsrcLeafWeb(data, rsrcOff, nameSub) : null;
      if (leaf !== null) {
        const dataRva = u32LE(data, leaf);
        const dataSz = u32LE(data, leaf + 4);
        if (dataRva !== null && dataSz !== null && dataSz > 0 && dataSz <= 512 * 1024) {
          const fOff = rvaToOff(dataRva);
          if (fOff !== null && fOff + dataSz <= data.length) {
            parseVsVersionInfoWeb(data.subarray(fOff, fOff + dataSz), fields);
          }
        }
      }
    }
  }
}

function parseElfFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  const cls = data[4] ?? 0;
  const endian = data[5] ?? 0;
  const osabi = data[7] ?? 0;
  const isLe = endian !== 2;
  const r16 = (off: number) => (isLe ? u16LE(data, off) : u16BE(data, off)) ?? 0;

  fields.push(['Class', cls === 1 ? 'ELF32' : cls === 2 ? 'ELF64' : 'Unknown']);
  fields.push(['Endianness', isLe ? 'Little Endian' : 'Big Endian']);
  const etype = r16(16);
  const typeMap: Record<number, string> = {
    1: 'Relocatable (ET_REL)',
    2: 'Executable (ET_EXEC)',
    3: 'Shared Object / PIE (ET_DYN)',
    4: 'Core Dump (ET_CORE)',
  };
  fields.push(['ELF Type', typeMap[etype] ?? 'Other']);
  const machine = r16(18);
  const machMap: Record<number, string> = {
    0x03: 'x86 (32-bit)',
    0x3e: 'x86_64',
    0x28: 'ARM',
    0xb7: 'AArch64 (ARM64)',
    0xf3: 'RISC-V',
    0x102: 'LoongArch',
  };
  fields.push(['Architecture', machMap[machine] ?? `0x${hexPad(machine, 4)}`]);
  const abiMap: Record<number, string> = { 0: 'System V', 3: 'Linux', 9: 'FreeBSD' };
  fields.push(['OS/ABI', abiMap[osabi] ?? `Other (${osabi})`]);
  const shnum = cls === 2 ? r16(60) : r16(48);
  fields.push(['Sections', String(shnum)]);
}

function isMachoBytes(data: Uint8Array): boolean {
  if (data.length < 28) return false;
  const m = u32BE(data, 0) ?? 0;
  return (
    m === 0xfeedface ||
    m === 0xcefaedfe ||
    m === 0xfeedfacf ||
    m === 0xcffaedfe ||
    m === 0xcafebabe
  );
}

function machoCpuNameWeb(cpu: number): string {
  if (cpu === 0x01000007) return 'x86_64';
  if (cpu === 0x0100000c) return 'arm64';
  if (cpu === 0x00000007) return 'i386';
  if (cpu === 0x0000000c) return 'arm';
  return 'Other';
}

function parseMachoFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  const magic = u32BE(data, 0) ?? 0;
  if (magic === 0xcafebabe) {
    const nfat = Math.min(16, u32BE(data, 4) ?? 0);
    fields.push(['Mach-O Container', `Universal Fat (${nfat} slices)`]);
    const archs: string[] = [];
    for (let i = 0; i < nfat; i++) {
      const cpu = u32BE(data, 8 + i * 20);
      if (cpu !== null) archs.push(machoCpuNameWeb(cpu));
    }
    if (archs.length > 0) fields.push(['Architectures', archs.join(', ')]);
    return;
  }
  const isLe = magic === 0xcefaedfe || magic === 0xcffaedfe;
  const is64 = magic === 0xfeedfacf || magic === 0xcffaedfe;
  const r32 = (off: number) => (isLe ? u32LE(data, off) : u32BE(data, off)) ?? 0;
  const cpu = r32(4);
  const filetype = r32(12);
  const ncmds = r32(16);
  fields.push(['Mach-O Class', is64 ? '64-bit' : '32-bit']);
  fields.push(['Architecture', machoCpuNameWeb(cpu)]);
  const ftMap: Record<number, string> = {
    1: 'Object (MH_OBJECT)',
    2: 'Executable (MH_EXECUTE)',
    6: 'Dynamic Library (MH_DYLIB)',
    8: 'Bundle (MH_BUNDLE)',
  };
  fields.push(['File Type', ftMap[filetype] ?? 'Other']);
  fields.push(['Load Commands', String(ncmds)]);
}

function isMp3BytesWeb(data: Uint8Array): boolean {
  if (data.length >= 3 && matchAscii(data, 0, 'ID3')) return true;
  if (data.length >= 2 && data[0] === 0xff && (data[1] & 0xe0) === 0xe0) return true;
  if (data.length >= 128 && matchAscii(data, data.length - 128, 'TAG')) return true;
  return false;
}

function decodeId3EncodedWeb(enc: number, body: Uint8Array): string {
  const slice = body.length > 4096 ? body.subarray(0, 4096) : body;
  if (enc === 0) {
    let s = '';
    for (let i = 0; i < slice.length; i++) s += String.fromCharCode(slice[i]);
    return s;
  }
  if (enc === 3) return decUtf8(slice);
  if (enc === 1) {
    if (slice.length >= 2 && slice[0] === 0xfe && slice[1] === 0xff) {
      try {
        return new TextDecoder('utf-16be', { fatal: false }).decode(slice.subarray(2));
      } catch {
        return decUtf8(slice.subarray(2));
      }
    }
    const start = slice.length >= 2 && slice[0] === 0xff && slice[1] === 0xfe ? 2 : 0;
    try {
      return new TextDecoder('utf-16le', { fatal: false }).decode(slice.subarray(start));
    } catch {
      return decUtf8(slice.subarray(start));
    }
  }
  if (enc === 2) {
    try {
      return new TextDecoder('utf-16be', { fatal: false }).decode(slice);
    } catch {
      return decUtf8(slice);
    }
  }
  return decUtf8(slice);
}

function decodeId3CommentWeb(payload: Uint8Array): string {
  if (payload.length <= 4) return '';
  const enc = payload[0];
  const rest = payload.subarray(4);
  if (enc === 1 || enc === 2) {
    for (let i = 0; i + 1 < rest.length; i += 2) {
      if (rest[i] === 0 && rest[i + 1] === 0) {
        return decodeId3EncodedWeb(enc, rest.subarray(i + 2));
      }
    }
  } else {
    const nul = rest.indexOf(0);
    if (nul >= 0) return decodeId3EncodedWeb(enc, rest.subarray(nul + 1));
  }
  return decodeId3EncodedWeb(enc, rest);
}

function parseMp3FileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  let audioStart = 0;
  const seen = new Map<string, string>();
  const ID3_MAP: Record<string, string> = {
    TIT2: 'Title',
    TPE1: 'Artist',
    TALB: 'Album',
    TPE2: 'Album Artist',
    TYER: 'Year',
    TDRC: 'Year',
    TRCK: 'Track',
    TCON: 'Genre',
    COMM: 'Comment',
    TENC: 'Encoder',
    TSSE: 'Encoder',
  };

  if (data.length >= 10 && matchAscii(data, 0, 'ID3')) {
    const verMaj = data[3];
    const verRev = data[4];
    const tagSize =
      ((data[6] & 0x7f) << 21) |
      ((data[7] & 0x7f) << 14) |
      ((data[8] & 0x7f) << 7) |
      (data[9] & 0x7f);
    fields.push(['ID3 Version', `ID3v2.${verMaj}.${verRev}`]);
    const tagEnd = Math.min(data.length, 10 + tagSize);
    audioStart = tagEnd;

    if (verMaj === 3 || verMaj === 4) {
      let pos = 10;
      let frames = 0;
      while (pos + 10 <= tagEnd && frames < 4096) {
        frames++;
        if (data[pos] === 0 && data[pos + 1] === 0 && data[pos + 2] === 0 && data[pos + 3] === 0) {
          break;
        }
        const frameSz =
          verMaj === 4
            ? ((data[pos + 4] & 0x7f) << 21) |
              ((data[pos + 5] & 0x7f) << 14) |
              ((data[pos + 6] & 0x7f) << 7) |
              (data[pos + 7] & 0x7f)
            : (u32BE(data, pos + 4) ?? 0);
        const nextPos = pos + 10 + frameSz;
        if (frameSz <= 0 || nextPos > tagEnd) break;
        const idStr = asciiAt(data, pos, 4);
        const label = ID3_MAP[idStr];
        if (label) {
          const payload = data.subarray(pos + 10, nextPos);
          const rawText =
            idStr === 'COMM'
              ? decodeId3CommentWeb(payload)
              : payload.length > 0
                ? decodeId3EncodedWeb(payload[0], payload.subarray(1))
                : '';
          const cleaned = cleanMetaValue(rawText);
          if (cleaned) seen.set(label, cleaned);
        }
        pos = nextPos;
      }
    }
  }

  // ID3v1 tail fallback
  if (data.length >= 128 && matchAscii(data, data.length - 128, 'TAG')) {
    const t = data.subarray(data.length - 128);
    const putV1 = (key: string, from: number, to: number) => {
      if (!seen.has(key)) {
        const s = cleanMetaValue(decUtf8(t.subarray(from, to)));
        if (s) seen.set(key, s);
      }
    };
    putV1('Title', 3, 33);
    putV1('Artist', 33, 63);
    putV1('Album', 63, 93);
    putV1('Year', 93, 97);
    putV1('Comment', 97, 125);
    if (t[125] === 0 && t[126] > 0 && !seen.has('Track')) {
      seen.set('Track', String(t[126]));
    }
  }

  // First MPEG-1 Layer III frame header
  const BITRATES = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
  const SAMPLERATES = [44100, 48000, 32000];
  const scanEnd = Math.min(audioStart + 8192, Math.max(0, data.length - 4));
  for (let i = audioStart; i < scanEnd; i++) {
    if (data[i] === 0xff && (data[i + 1] & 0xe0) === 0xe0) {
      const verBits = (data[i + 1] >> 3) & 0x03;
      const layerBits = (data[i + 1] >> 1) & 0x03;
      const brIdx = (data[i + 2] >> 4) & 0x0f;
      const srIdx = (data[i + 2] >> 2) & 0x03;
      const chMode = (data[i + 3] >> 6) & 0x03;
      if (verBits === 3 && layerBits === 1 && brIdx >= 1 && brIdx < 15 && srIdx < 3) {
        fields.push(['MPEG Profile', 'MPEG-1 Layer III']);
        fields.push(['Bitrate', `${BITRATES[brIdx]} kbps`]);
        fields.push(['Sample Rate', `${SAMPLERATES[srIdx]} Hz`]);
        fields.push([
          'Channels',
          chMode === 0 ? 'Stereo' : chMode === 1 ? 'Joint Stereo' : chMode === 2 ? 'Dual Channel' : 'Mono',
        ]);
        break;
      }
    }
  }

  for (const k of Array.from(seen.keys()).sort()) {
    fields.push([k, seen.get(k)!]);
  }
}

function normalizeAudioTagWeb(raw: string): string {
  const up = raw.trim().toUpperCase();
  const map: Record<string, string> = {
    TITLE: 'Title',
    ARTIST: 'Artist',
    ALBUM: 'Album',
    ALBUMARTIST: 'Album Artist',
    DATE: 'Year',
    YEAR: 'Year',
    TRACKNUMBER: 'Track',
    GENRE: 'Genre',
    COMMENT: 'Comment',
    DESCRIPTION: 'Comment',
  };
  return map[up] ?? up;
}

function parseVorbisCommentWeb(block: Uint8Array, fields: [string, string][]): void {
  const vendorLen = u32LE(block, 0);
  if (vendorLen === null || 4 + vendorLen > block.length) return;
  let pos = 4;
  const vendor = cleanMetaValue(decUtf8(block.subarray(pos, pos + vendorLen)));
  if (vendor) fields.push(['Encoder', vendor]);
  pos += vendorLen;
  const countRaw = u32LE(block, pos);
  if (countRaw === null) return;
  const count = Math.min(128, countRaw);
  pos += 4;
  for (let i = 0; i < count; i++) {
    const clen = u32LE(block, pos);
    if (clen === null) break;
    pos += 4;
    if (pos + clen > block.length) break;
    const s = decUtf8(block.subarray(pos, pos + clen));
    const eq = s.indexOf('=');
    if (eq > 0) {
      const k = normalizeAudioTagWeb(s.slice(0, eq));
      const v = cleanMetaValue(s.slice(eq + 1));
      if (v) fields.push([k, v]);
    }
    pos += clen;
  }
}

function parseFlacFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  let pos = 4;
  let blocks = 0;
  while (pos + 4 <= data.length && blocks < 4096 && fields.length < 256) {
    blocks++;
    const hdr = data[pos];
    const isLast = (hdr & 0x80) !== 0;
    const blockType = hdr & 0x7f;
    const len = (data[pos + 1] << 16) | (data[pos + 2] << 8) | data[pos + 3];
    pos += 4;
    if (pos + len > data.length) break;
    const block = data.subarray(pos, pos + len);
    if (blockType === 0 && block.length >= 18) {
      const sr = (block[10] << 12) | (block[11] << 4) | (block[12] >> 4);
      const ch = ((block[12] >> 1) & 0x07) + 1;
      const bps = (((block[12] & 0x01) << 4) | ((block[13] >> 4) & 0x0f)) + 1;
      const totalSamples =
        (block[13] & 0x0f) * 0x100000000 +
        (((block[14] << 24) | (block[15] << 16) | (block[16] << 8) | block[17]) >>> 0);
      fields.push(['Sample Rate', `${sr} Hz`]);
      fields.push(['Channels', String(ch)]);
      fields.push(['Bits Per Sample', `${bps}-bit`]);
      if (sr > 0 && totalSamples > 0) {
        fields.push(['Duration', `${(totalSamples / sr).toFixed(2)} s`]);
      }
    } else if (blockType === 4) {
      parseVorbisCommentWeb(block, fields);
    }
    pos += len;
    if (isLast) break;
  }
}

function parseWavFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  let pos = 12;
  let byteRate = 0;
  let dataBytes = 0;
  let chunks = 0;
  const INFO_MAP: Record<string, string> = {
    INAM: 'Title',
    IART: 'Artist',
    IPRD: 'Album',
    ICRD: 'Year',
    IGNR: 'Genre',
    ICMT: 'Comment',
    ISFT: 'Encoder',
  };
  while (pos + 8 <= data.length && chunks < 4096 && fields.length < 256) {
    chunks++;
    const id = asciiAt(data, pos, 4);
    const sz = u32LE(data, pos + 4) ?? 0;
    pos += 8;
    const end = Math.min(data.length, pos + sz);
    const chunk = data.subarray(pos, end);
    if (id === 'fmt ' && chunk.length >= 16) {
      const fmtTag = u16LE(chunk, 0) ?? 0;
      const ch = u16LE(chunk, 2) ?? 0;
      const sr = u32LE(chunk, 4) ?? 0;
      byteRate = u32LE(chunk, 8) ?? 0;
      const bps = u16LE(chunk, 14) ?? 0;
      fields.push([
        'Codec',
        fmtTag === 1 ? 'PCM' : fmtTag === 3 ? 'IEEE Float' : `Compressed WAV (0x${hexPad(fmtTag, 4)})`,
      ]);
      fields.push(['Sample Rate', `${sr} Hz`]);
      fields.push(['Channels', String(ch)]);
      fields.push(['Bits Per Sample', `${bps}-bit`]);
    } else if (id === 'data') {
      dataBytes = sz;
    } else if (id === 'LIST' && chunk.length >= 4 && asciiAt(chunk, 0, 4) === 'INFO') {
      let p2 = 4;
      let sub = 0;
      while (p2 + 8 <= chunk.length && sub < 256 && fields.length < 256) {
        sub++;
        const tid = asciiAt(chunk, p2, 4);
        const tsz = u32LE(chunk, p2 + 4) ?? 0;
        p2 += 8;
        const tend = Math.min(chunk.length, p2 + tsz);
        const label = INFO_MAP[tid];
        if (label) {
          const val = cleanMetaValue(decUtf8(chunk.subarray(p2, tend)));
          if (val) fields.push([label, val]);
        }
        p2 = tend + (tsz % 2);
      }
    }
    pos = end + (sz % 2);
  }
  if (byteRate > 0 && dataBytes > 0) {
    fields.push(['Duration', `${(dataBytes / byteRate).toFixed(2)} s`]);
  }
}

function parseOggFileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  const limit = Math.min(data.length, 256 * 1024);
  const vorbisId = new Uint8Array([0x01, 0x76, 0x6f, 0x72, 0x62, 0x69, 0x73]);
  const pos = findBytesPattern(data, vorbisId, 0, limit);
  if (pos >= 0 && pos + 28 <= data.length) {
    const ch = data[pos + 11];
    const sr = u32LE(data, pos + 12) ?? 0;
    const brNom = u32LE(data, pos + 20) ?? 0;
    fields.push(['Codec', 'Ogg Vorbis']);
    fields.push(['Sample Rate', `${sr} Hz`]);
    fields.push(['Channels', String(ch)]);
    if (brNom > 0) fields.push(['Bitrate', `${Math.floor(brNom / 1000)} kbps`]);
    const cPos = findBytesPattern(
      data,
      new Uint8Array([0x03, 0x76, 0x6f, 0x72, 0x62, 0x69, 0x73]),
      0,
      limit,
    );
    if (cPos >= 0 && cPos + 7 < data.length) {
      parseVorbisCommentWeb(data.subarray(cPos + 7), fields);
    }
    return;
  }
  const opusHead = new TextEncoder().encode('OpusHead');
  const oPos = findBytesPattern(data, opusHead, 0, limit);
  if (oPos >= 0 && oPos + 16 <= data.length) {
    const ch = data[oPos + 9];
    const sr = u32LE(data, oPos + 12) ?? 0;
    fields.push(['Codec', 'Ogg Opus']);
    fields.push(['Channels', String(ch)]);
    if (sr > 0) fields.push(['Input Sample Rate', `${sr} Hz`]);
    const tPos = findBytesPattern(data, new TextEncoder().encode('OpusTags'), 0, limit);
    if (tPos >= 0 && tPos + 8 < data.length) {
      parseVorbisCommentWeb(data.subarray(tPos + 8), fields);
    }
  }
}

function mp4AtomLabelWeb(fourcc: Uint8Array): string | null {
  if (fourcc.length !== 4) return null;
  if (fourcc[0] === 0xa9) {
    const tail = asciiAt(fourcc, 1, 3);
    if (tail === 'nam') return 'Title';
    if (tail === 'ART') return 'Artist';
    if (tail === 'alb') return 'Album';
    if (tail === 'day') return 'Year';
    if (tail === 'gen') return 'Genre';
    if (tail === 'cmt') return 'Comment';
    if (tail === 'too') return 'Encoder';
  }
  if (asciiAt(fourcc, 0, 4) === 'aART') return 'Album Artist';
  return null;
}

function walkMp4BoxesWeb(slice: Uint8Array, depth: number, fields: [string, string][]): void {
  if (depth > 8) return;
  let off = 0;
  while (off + 8 <= slice.length) {
    const size32 = u32BE(slice, off) ?? 0;
    const fourcc = slice.subarray(off + 4, off + 8);
    let hdrLen = 8;
    let boxSize = size32;
    if (size32 === 1) {
      if (off + 16 > slice.length) break;
      const sz64 = u64BE(slice, off + 8) ?? 0;
      hdrLen = 16;
      boxSize = Math.min(sz64, slice.length - off);
    } else if (size32 === 0) {
      boxSize = slice.length - off;
    }
    if (boxSize < hdrLen || off + boxSize > slice.length) break;
    const body = slice.subarray(off + hdrLen, off + boxSize);
    const name = asciiAt(fourcc, 0, 4);
    if (name === 'moov' || name === 'udta' || name === 'ilst') {
      walkMp4BoxesWeb(body, depth + 1, fields);
    } else if (name === 'meta') {
      if (body.length > 4) walkMp4BoxesWeb(body.subarray(4), depth + 1, fields);
    } else {
      const label = mp4AtomLabelWeb(fourcc);
      if (label) {
        let childOff = 0;
        while (childOff + 16 <= body.length) {
          const csz = u32BE(body, childOff) ?? 0;
          if (csz < 8 || childOff + csz > body.length) break;
          if (asciiAt(body, childOff + 4, 4) === 'data' && csz > 16) {
            const val = cleanMetaValue(decUtf8(body.subarray(childOff + 16, childOff + csz)));
            if (val && !fields.some(([k]) => k === label)) {
              fields.push([label, val]);
            }
            break;
          }
          childOff += csz;
        }
      }
    }
    off += boxSize;
  }
}

function parseMp4FileInfoWeb(data: Uint8Array, fields: [string, string][]): void {
  if (data.length >= 12) {
    const brand = cleanMetaValue(decUtf8(data.subarray(8, 12)));
    if (brand) fields.push(['Major Brand', brand]);
  }
  walkMp4BoxesWeb(data, 0, fields);
}

/**
 * Inspects executable headers (PE/ELF/Mach-O) and audio container metadata (MP3/FLAC/WAV/OGG/MP4)
 * completely offline in pure TypeScript.
 */
export function inspectFileInfoBytesWeb(
  pathLabel: string,
  data: Uint8Array,
  fileSize: number,
  sha256: string,
): FileInfoSummary {
  const fields: [string, string][] = [];
  let category = 'binary';
  let format = 'BIN File';

  if (isPeBytes(data)) {
    parsePeFileInfoWeb(data, fields);
    category = 'executable';
    format = 'Windows PE';
  } else if (data.length >= 52 && data[0] === 0x7f && matchAscii(data, 1, 'ELF')) {
    parseElfFileInfoWeb(data, fields);
    category = 'executable';
    format = 'ELF Binary';
  } else if (isMachoBytes(data)) {
    parseMachoFileInfoWeb(data, fields);
    category = 'executable';
    format = 'Mach-O Binary';
  } else if (data.length >= 4 && matchAscii(data, 0, 'fLaC')) {
    parseFlacFileInfoWeb(data, fields);
    category = 'audio';
    format = 'FLAC Audio';
  } else if (data.length >= 12 && matchAscii(data, 0, 'RIFF') && matchAscii(data, 8, 'WAVE')) {
    parseWavFileInfoWeb(data, fields);
    category = 'audio';
    format = 'WAV Audio';
  } else if (data.length >= 4 && matchAscii(data, 0, 'OggS')) {
    parseOggFileInfoWeb(data, fields);
    category = 'audio';
    format = 'OGG Audio';
  } else if (data.length >= 12 && matchAscii(data, 4, 'ftyp')) {
    parseMp4FileInfoWeb(data, fields);
    category = 'audio';
    format = 'MP4 / M4A Media';
  } else if (isMp3BytesWeb(data)) {
    parseMp3FileInfoWeb(data, fields);
    category = 'audio';
    format = 'MP3 Audio';
  } else {
    const rawExt = pathLabel.split('.').pop() || '';
    const cleanExt = rawExt.replace(/[^A-Za-z0-9]/g, '').slice(0, 12).toUpperCase();
    format = `${cleanExt || 'BIN'} File`;
  }

  return {
    path: pathLabel,
    category,
    format,
    fileSize,
    sha256,
    fields,
  };
}

export async function inspectFileInfoWeb(path: string): Promise<FileInfoSummary> {
  const src = await openByteSourceWeb(path, true);
  const fileSize = src.size;
  const prefixLen = Math.min(fileSize, MAX_FILE_INFO_PREFIX_BYTES);
  const prefix = prefixLen > 0 ? await src.read(0, prefixLen) : new Uint8Array();
  const sha =
    fileSize <= MAX_FILE_INFO_PREFIX_BYTES
      ? await sha256BytesWeb(prefix)
      : await hashFileStreamingWeb(path, fileSize);
  return inspectFileInfoBytesWeb(path, prefix, fileSize, sha);
}

export function buildFileInfoCompareWeb(
  left: FileInfoSummary,
  right: FileInfoSummary,
): FileInfoCompare {
  const rows: MetadataRow[] = [];
  const pushBasic = (key: string, label: string, l: string, r: string) => {
    rows.push({ key, group: 'basic', label, left: l, right: r, differs: l !== r });
  };
  pushBasic('format', 'Format', left.format, right.format);
  pushBasic('fileSize', 'File Size', `${left.fileSize} B`, `${right.fileSize} B`);
  pushBasic('sha256', 'SHA-256', left.sha256, right.sha256);

  const orderedKeys: string[] = [];
  const leftMap = new Map<string, string>();
  const rightMap = new Map<string, string>();
  for (const [k, v] of left.fields) {
    if (!leftMap.has(k)) {
      orderedKeys.push(k);
      leftMap.set(k, v);
    }
  }
  for (const [k, v] of right.fields) {
    if (!rightMap.has(k)) {
      if (!leftMap.has(k)) orderedKeys.push(k);
      rightMap.set(k, v);
    }
  }
  const groupName =
    left.category === 'audio' || right.category === 'audio'
      ? 'audio'
      : left.category === 'executable' || right.category === 'executable'
        ? 'version'
        : 'meta';
  for (const key of orderedKeys) {
    const l = leftMap.get(key) ?? null;
    const r = rightMap.get(key) ?? null;
    rows.push({
      key: `${groupName}.${key}`,
      group: groupName,
      label: key,
      left: l,
      right: r,
      differs: l !== r,
    });
  }
  return {
    left,
    right,
    rows,
    differingRows: rows.filter((r) => r.differs).length,
  };
}

/** Compares executable headers and audio tag metadata of two files side-by-side offline. */
export async function compareFileInfoWeb(
  leftPath: string,
  rightPath: string,
): Promise<FileInfoCompare> {
  const [left, right] = await Promise.all([
    inspectFileInfoWeb(leftPath),
    inspectFileInfoWeb(rightPath),
  ]);
  return buildFileInfoCompareWeb(left, right);
}

// ============================================================================
// Pure-TS Binary Structure Templates Parser (`inspectBinaryStructureWeb`)
// ============================================================================

export interface BinaryFieldNode {
  name: string;
  offset: number;
  length: number;
  valueDisplay: string;
  fieldType: string;
  children: BinaryFieldNode[];
}

export interface BinaryStructureReport {
  formatName: string;
  fileSize: number;
  nodes: BinaryFieldNode[];
}

function makeNode(
  name: string,
  offset: number,
  length: number,
  valueDisplay: string,
  fieldType: string,
  children: BinaryFieldNode[] = [],
): BinaryFieldNode {
  return { name, offset, length, valueDisplay, fieldType, children };
}

function parsePeStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const nodes: BinaryFieldNode[] = [];
  const peOff = u32LE(b, 0x3c) ?? 0;
  nodes.push(
    makeNode('DOS Header (IMAGE_DOS_HEADER)', 0, 64, 'MZ', 'struct', [
      makeNode('e_magic', 0, 2, '0x5A4D ("MZ")', 'u16'),
      makeNode('e_lfanew', 0x3c, 4, `0x${hexPad(peOff, 8)} (${peOff})`, 'u32'),
    ]),
  );
  if (peOff + 24 > b.length) return nodes;
  nodes.push(makeNode('PE Signature', peOff, 4, '"PE\\0\\0"', 'magic'));

  const coff = peOff + 4;
  const machine = u16LE(b, coff) ?? 0;
  const numSec = u16LE(b, coff + 2) ?? 0;
  const ts = u32LE(b, coff + 4) ?? 0;
  const optSz = u16LE(b, coff + 16) ?? 0;
  const chars = u16LE(b, coff + 18) ?? 0;
  nodes.push(
    makeNode('COFF File Header', coff, 20, `${numSec} sections`, 'struct', [
      makeNode('Machine', coff, 2, `0x${hexPad(machine, 4)}`, 'u16'),
      makeNode('NumberOfSections', coff + 2, 2, String(numSec), 'u16'),
      makeNode('TimeDateStamp', coff + 4, 4, `0x${hexPad(ts, 8)}`, 'u32'),
      makeNode('SizeOfOptionalHeader', coff + 16, 2, String(optSz), 'u16'),
      makeNode('Characteristics', coff + 18, 2, `0x${hexPad(chars, 4)}`, 'u16'),
    ]),
  );

  const opt = coff + 20;
  if (optSz >= 24 && opt + optSz <= b.length) {
    const magic = u16LE(b, opt) ?? 0;
    const is64 = magic === 0x20b;
    const ep = u32LE(b, opt + 16) ?? 0;
    const optKids: BinaryFieldNode[] = [
      makeNode('Magic', opt, 2, is64 ? '0x020B (PE32+)' : '0x010B (PE32)', 'u16'),
      makeNode('LinkerVersion', opt + 2, 2, `${b[opt + 2]}.${b[opt + 3]}`, 'u8[2]'),
      makeNode('AddressOfEntryPoint', opt + 16, 4, `0x${hexPad(ep, 8)}`, 'u32'),
    ];
    if (optSz >= 70) {
      const subsys = u16LE(b, opt + 68) ?? 0;
      optKids.push(makeNode('Subsystem', opt + 68, 2, `0x${hexPad(subsys, 4)}`, 'u16'));
    }
    nodes.push(
      makeNode(
        'Optional Header',
        opt,
        optSz,
        is64 ? 'PE32+ (64-bit)' : 'PE32 (32-bit)',
        'struct',
        optKids,
      ),
    );
  }

  const secTable = opt + optSz;
  const secCount = Math.min(numSec, 96);
  const secChildren: BinaryFieldNode[] = [];
  for (let s = 0; s < secCount; s++) {
    const off = secTable + s * 40;
    if (off + 40 > b.length) break;
    const rawName = cleanMetaValue(decUtf8(b.subarray(off, off + 8)));
    const vsz = u32LE(b, off + 8) ?? 0;
    const va = u32LE(b, off + 12) ?? 0;
    const rsz = u32LE(b, off + 16) ?? 0;
    const rptr = u32LE(b, off + 20) ?? 0;
    secChildren.push(
      makeNode(rawName || `Section #${s}`, off, 40, `RVA 0x${hexPad(va, 8)}, Raw ${rsz} B`, 'section', [
        makeNode('VirtualSize', off + 8, 4, `0x${hexPad(vsz, 8)} (${vsz})`, 'u32'),
        makeNode('VirtualAddress', off + 12, 4, `0x${hexPad(va, 8)}`, 'u32'),
        makeNode('SizeOfRawData', off + 16, 4, `${rsz} B`, 'u32'),
        makeNode('PointerToRawData', off + 20, 4, `0x${hexPad(rptr, 8)}`, 'u32'),
      ]),
    );
  }
  if (secChildren.length > 0) {
    nodes.push(makeNode('Section Table', secTable, secChildren.length * 40, `${secChildren.length} sections`, 'array', secChildren));
  }
  return nodes;
}

function parseElfStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const cls = b[4];
  const is64 = cls === 2;
  const isLe = b[5] !== 2;
  const r16 = (off: number) => (isLe ? u16LE(b, off) : u16BE(b, off)) ?? 0;
  const r32 = (off: number) => (isLe ? u32LE(b, off) : u32BE(b, off)) ?? 0;
  const r64 = (off: number) => (isLe ? u64LE(b, off) : u64BE(b, off)) ?? 0;

  const nodes: BinaryFieldNode[] = [
    makeNode('e_ident (ELF Identification)', 0, 16, is64 ? 'ELF64' : 'ELF32', 'struct', [
      makeNode('EI_MAG', 0, 4, '7F 45 4C 46 ("\\x7fELF")', 'magic'),
      makeNode('EI_CLASS', 4, 1, is64 ? '2 (ELF64)' : '1 (ELF32)', 'u8'),
      makeNode('EI_DATA', 5, 1, isLe ? '1 (Little Endian)' : '2 (Big Endian)', 'u8'),
      makeNode('EI_VERSION', 6, 1, String(b[6]), 'u8'),
      makeNode('EI_OSABI', 7, 1, String(b[7]), 'u8'),
    ]),
  ];

  const eType = r16(16);
  const eMachine = r16(18);
  const hdrLen = is64 ? 64 : 52;
  const eEntry = is64 ? r64(24) : r32(24);
  const ePhoff = is64 ? r64(32) : r32(28);
  const eShoff = is64 ? r64(40) : r32(32);
  const ePhentsize = is64 ? r16(54) : r16(42);
  const ePhnum = is64 ? r16(56) : r16(44);
  const eShentsize = is64 ? r16(58) : r16(46);
  const eShnum = is64 ? r16(60) : r16(48);

  nodes.push(
    makeNode('ELF Header', 16, Math.min(hdrLen - 16, b.length - 16), `type=${eType}, machine=0x${hexPad(eMachine, 4)}`, 'struct', [
      makeNode('e_type', 16, 2, String(eType), 'u16'),
      makeNode('e_machine', 18, 2, `0x${hexPad(eMachine, 4)}`, 'u16'),
      makeNode('e_entry', 24, is64 ? 8 : 4, `0x${eEntry.toString(16).toUpperCase()}`, is64 ? 'u64' : 'u32'),
      makeNode('e_phoff', is64 ? 32 : 28, is64 ? 8 : 4, `0x${ePhoff.toString(16).toUpperCase()}`, is64 ? 'u64' : 'u32'),
      makeNode('e_shoff', is64 ? 40 : 32, is64 ? 8 : 4, `0x${eShoff.toString(16).toUpperCase()}`, is64 ? 'u64' : 'u32'),
      makeNode('e_phnum', is64 ? 56 : 44, 2, String(ePhnum), 'u16'),
      makeNode('e_shnum', is64 ? 60 : 48, 2, String(eShnum), 'u16'),
    ]),
  );

  if (ePhoff > 0 && ePhnum > 0 && ePhentsize >= 32 && ePhoff < b.length) {
    const phKids: BinaryFieldNode[] = [];
    const cnt = Math.min(ePhnum, 64);
    for (let i = 0; i < cnt; i++) {
      const off = ePhoff + i * ePhentsize;
      if (off + ePhentsize > b.length) break;
      const pType = r32(off);
      const pOffset = is64 ? r64(off + 8) : r32(off + 4);
      const pFilesz = is64 ? r64(off + 32) : r32(off + 16);
      phKids.push(
        makeNode(`Program Header #${i}`, off, ePhentsize, `type=0x${hexPad(pType, 8)}, off=0x${pOffset.toString(16)}, sz=${pFilesz} B`, 'struct'),
      );
    }
    if (phKids.length > 0) {
      nodes.push(makeNode('Program Headers', ePhoff, phKids.length * ePhentsize, `${phKids.length} entries`, 'array', phKids));
    }
  }

  if (eShoff > 0 && eShnum > 0 && eShentsize >= 40 && eShoff < b.length) {
    const shKids: BinaryFieldNode[] = [];
    const cnt = Math.min(eShnum, 128);
    for (let i = 0; i < cnt; i++) {
      const off = eShoff + i * eShentsize;
      if (off + eShentsize > b.length) break;
      const shType = r32(off + 4);
      const shOffset = is64 ? r64(off + 24) : r32(off + 16);
      const shSize = is64 ? r64(off + 32) : r32(off + 20);
      shKids.push(
        makeNode(`Section Header #${i}`, off, eShentsize, `type=${shType}, off=0x${shOffset.toString(16)}, sz=${shSize} B`, 'struct'),
      );
    }
    if (shKids.length > 0) {
      nodes.push(makeNode('Section Headers', eShoff, shKids.length * eShentsize, `${shKids.length} entries`, 'array', shKids));
    }
  }

  return nodes;
}

function parseMachoStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const magic = u32BE(b, 0) ?? 0;
  if (magic === 0xcafebabe) {
    const nfat = Math.min(16, u32BE(b, 4) ?? 0);
    const children: BinaryFieldNode[] = [];
    for (let i = 0; i < nfat; i++) {
      const off = 8 + i * 20;
      if (off + 20 > b.length) break;
      const cpu = u32BE(b, off) ?? 0;
      const sliceOff = u32BE(b, off + 8) ?? 0;
      const sliceSz = u32BE(b, off + 12) ?? 0;
      children.push(
        makeNode(`Arch Slice #${i}`, off, 20, `${machoCpuNameWeb(cpu)} @ 0x${hexPad(sliceOff, 8)} (${sliceSz} B)`, 'struct'),
      );
    }
    return [makeNode('Mach-O Fat Header', 0, 8 + children.length * 20, `${nfat} architectures`, 'struct', children)];
  }

  const isLe = magic === 0xcefaedfe || magic === 0xcffaedfe;
  const is64 = magic === 0xfeedfacf || magic === 0xcffaedfe;
  const r32 = (off: number) => (isLe ? u32LE(b, off) : u32BE(b, off)) ?? 0;
  const hdrLen = is64 ? 32 : 28;
  const cpu = r32(4);
  const filetype = r32(12);
  const ncmds = r32(16);
  const szCmds = r32(20);
  const flags = r32(24);

  const nodes: BinaryFieldNode[] = [
    makeNode('Mach-O Header', 0, hdrLen, `${is64 ? '64-bit' : '32-bit'} ${machoCpuNameWeb(cpu)}`, 'struct', [
      makeNode('magic', 0, 4, `0x${hexPad(magic, 8)}`, 'magic'),
      makeNode('cputype', 4, 4, `${machoCpuNameWeb(cpu)} (0x${hexPad(cpu, 8)})`, 'u32'),
      makeNode('filetype', 12, 4, String(filetype), 'u32'),
      makeNode('ncmds', 16, 4, String(ncmds), 'u32'),
      makeNode('sizeofcmds', 20, 4, `${szCmds} B`, 'u32'),
      makeNode('flags', 24, 4, `0x${hexPad(flags, 8)}`, 'u32'),
    ]),
  ];

  const LC_NAMES: Record<number, string> = {
    0x1: 'LC_SEGMENT',
    0x2: 'LC_SYMTAB',
    0xc: 'LC_LOAD_DYLIB',
    0x19: 'LC_SEGMENT_64',
    0x1b: 'LC_UUID',
    0x1d: 'LC_CODE_SIGNATURE',
    0x80000028: 'LC_MAIN',
  };
  let pos = hdrLen;
  const cmdKids: BinaryFieldNode[] = [];
  for (let i = 0; i < Math.min(ncmds, 128) && pos + 8 <= b.length; i++) {
    const cmd = r32(pos);
    const cmdsize = r32(pos + 4);
    if (cmdsize < 8 || pos + cmdsize > b.length) break;
    const label = LC_NAMES[cmd] ?? `LC_0x${hexPad(cmd, 8)}`;
    let detail = `${cmdsize} B`;
    if ((cmd === 0x19 || cmd === 0x1) && cmdsize >= 24) {
      const segName = cleanMetaValue(decUtf8(b.subarray(pos + 8, pos + 24)));
      if (segName) detail = `${segName} (${cmdsize} B)`;
    }
    cmdKids.push(makeNode(label, pos, cmdsize, detail, 'loadCommand'));
    pos += cmdsize;
  }
  if (cmdKids.length > 0) {
    nodes.push(makeNode('Load Commands', hdrLen, Math.max(0, pos - hdrLen), `${cmdKids.length} commands`, 'array', cmdKids));
  }
  return nodes;
}

function parsePngStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const nodes: BinaryFieldNode[] = [
    makeNode('PNG Signature', 0, 8, '89 50 4E 47 0D 0A 1A 0A', 'magic'),
  ];
  let pos = 8;
  let chunks = 0;
  while (pos + 12 <= b.length && chunks < 256) {
    chunks++;
    const len = u32BE(b, pos) ?? 0;
    const type = asciiAt(b, pos + 4, 4);
    const total = 12 + len;
    if (pos + total > b.length) break;
    const crc = u32BE(b, pos + 8 + len) ?? 0;
    const kids: BinaryFieldNode[] = [
      makeNode('Length', pos, 4, `${len} B`, 'u32'),
      makeNode('Type', pos + 4, 4, type, 'fourcc'),
    ];
    if (type === 'IHDR' && len >= 13) {
      const w = u32BE(b, pos + 8) ?? 0;
      const h = u32BE(b, pos + 12) ?? 0;
      const bd = b[pos + 16];
      const ct = b[pos + 17];
      kids.push(
        makeNode('Width', pos + 8, 4, String(w), 'u32'),
        makeNode('Height', pos + 12, 4, String(h), 'u32'),
        makeNode('BitDepth', pos + 16, 1, String(bd), 'u8'),
        makeNode('ColorType', pos + 17, 1, String(ct), 'u8'),
      );
    }
    kids.push(makeNode('CRC-32', pos + 8 + len, 4, `0x${hexPad(crc, 8)}`, 'u32'));
    nodes.push(makeNode(`Chunk: ${type}`, pos, total, `${len} B, CRC=0x${hexPad(crc, 8)}`, 'chunk', kids));
    pos += total;
    if (type === 'IEND') break;
  }
  return nodes;
}

function parseZipStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const nodes: BinaryFieldNode[] = [];
  let pos = 0;
  let count = 0;
  while (pos + 30 <= b.length && count < 128) {
    const sig = u32LE(b, pos);
    if (sig !== 0x04034b50) break;
    count++;
    const flags = u16LE(b, pos + 6) ?? 0;
    const method = u16LE(b, pos + 8) ?? 0;
    const crc = u32LE(b, pos + 14) ?? 0;
    const compSz = u32LE(b, pos + 18) ?? 0;
    const uncompSz = u32LE(b, pos + 22) ?? 0;
    const nameLen = u16LE(b, pos + 26) ?? 0;
    const extraLen = u16LE(b, pos + 28) ?? 0;
    const hdrLen = 30 + nameLen + extraLen;
    if (pos + hdrLen > b.length) break;
    const name = decUtf8(b.subarray(pos + 30, pos + 30 + nameLen));
    nodes.push(
      makeNode(`Local Header: ${name || `#${count}`}`, pos, hdrLen, `method=${method}, ${uncompSz} B`, 'zipEntry', [
        makeNode('Flags', pos + 6, 2, `0x${hexPad(flags, 4)}`, 'u16'),
        makeNode('Compression', pos + 8, 2, method === 0 ? 'Stored (0)' : method === 8 ? 'Deflate (8)' : String(method), 'u16'),
        makeNode('CRC-32', pos + 14, 4, `0x${hexPad(crc, 8)}`, 'u32'),
        makeNode('CompressedSize', pos + 18, 4, `${compSz} B`, 'u32'),
        makeNode('UncompressedSize', pos + 22, 4, `${uncompSz} B`, 'u32'),
        makeNode('FileName', pos + 30, nameLen, name, 'string'),
      ]),
    );
    const next = pos + hdrLen + compSz;
    if (next <= pos || next > b.length) break;
    pos = next;
  }

  // Locate ZIP64 EOCD Locator / standard EOCD at tail
  const minPos = Math.max(0, b.length - 65557);
  for (let i = b.length - 22; i >= minPos; i--) {
    if (b[i] === 0x50 && b[i + 1] === 0x4b && b[i + 2] === 0x05 && b[i + 3] === 0x06) {
      if (i >= 20 && u32LE(b, i - 20) === 0x07064b50) {
        const z64Off = u64LE(b, i - 12) ?? 0;
        nodes.push(
          makeNode('ZIP64 EOCD Locator', i - 20, 20, `ZIP64 EOCD @ 0x${z64Off.toString(16).toUpperCase()}`, 'struct'),
        );
      }
      const entries = u16LE(b, i + 10) ?? 0;
      const cdSize = u32LE(b, i + 12) ?? 0;
      const cdOff = u32LE(b, i + 16) ?? 0;
      nodes.push(
        makeNode('End of Central Directory (EOCD)', i, b.length - i, `${entries} entries, CD @ 0x${hexPad(cdOff, 8)}`, 'struct', [
          makeNode('TotalEntries', i + 10, 2, String(entries), 'u16'),
          makeNode('CentralDirSize', i + 12, 4, `${cdSize} B`, 'u32'),
          makeNode('CentralDirOffset', i + 16, 4, `0x${hexPad(cdOff, 8)}`, 'u32'),
        ]),
      );
      break;
    }
  }
  return nodes;
}

function parsePdfStructureWeb(b: Uint8Array): BinaryFieldNode[] {
  const text = decUtf8(b.subarray(0, Math.min(b.length, 512 * 1024)));
  const nodes: BinaryFieldNode[] = [];
  const firstNl = text.indexOf('\n');
  const headerLine = (firstNl >= 0 ? text.slice(0, firstNl) : text.slice(0, 32)).replace(/\r$/, '');
  nodes.push(makeNode('PDF Header', 0, headerLine.length, headerLine, 'header'));

  const objRe = /(\d+)\s+(\d+)\s+obj\b/g;
  const objKids: BinaryFieldNode[] = [];
  let m: RegExpExecArray | null;
  while ((m = objRe.exec(text)) !== null && objKids.length < 64) {
    objKids.push(makeNode(`Object ${m[1]} ${m[2]}`, m.index, m[0].length, `${m[1]} ${m[2]} obj`, 'object'));
  }
  if (objKids.length > 0) {
    nodes.push(makeNode('Indirect Objects', objKids[0].offset, objKids.length, `${objKids.length} object(s) scanned`, 'array', objKids));
  }
  const xrefPos = text.lastIndexOf('xref');
  if (xrefPos >= 0) {
    nodes.push(makeNode('Cross-Reference Table (xref)', xrefPos, 4, `Offset 0x${hexPad(xrefPos, 8)}`, 'section'));
  }
  const trailerPos = text.lastIndexOf('trailer');
  if (trailerPos >= 0) {
    nodes.push(makeNode('PDF Trailer', trailerPos, Math.min(128, text.length - trailerPos), `Offset 0x${hexPad(trailerPos, 8)}`, 'section'));
  }
  const eofPos = text.lastIndexOf('%%EOF');
  if (eofPos >= 0) {
    nodes.push(makeNode('EOF Marker', eofPos, 5, '%%EOF', 'marker'));
  }
  return nodes;
}

function readVarintWeb(b: Uint8Array, start: number): { value: number; end: number } | null {
  let val = 0;
  let mul = 1;
  let pos = start;
  for (let i = 0; i < 10 && pos < b.length; i++) {
    const byte = b[pos++];
    val += (byte & 0x7f) * mul;
    if ((byte & 0x80) === 0) return { value: val, end: pos };
    mul *= 128;
  }
  return null;
}

function parseProtobufNodesWeb(
  b: Uint8Array,
  baseOffset: number,
  depth: number,
): BinaryFieldNode[] | null {
  if (b.length === 0 || depth > 3) return null;
  const nodes: BinaryFieldNode[] = [];
  let pos = 0;
  while (pos < b.length && nodes.length < 128) {
    const fieldStart = pos;
    const tagRes = readVarintWeb(b, pos);
    if (!tagRes) return null;
    pos = tagRes.end;
    const fieldNumber = Math.floor(tagRes.value / 8);
    const wireType = tagRes.value & 7;
    if (fieldNumber <= 0 || fieldNumber > 536_870_911) return null;

    if (wireType === 0) {
      const valRes = readVarintWeb(b, pos);
      if (!valRes) return null;
      pos = valRes.end;
      nodes.push(
        makeNode(`field #${fieldNumber} (varint)`, baseOffset + fieldStart, pos - fieldStart, String(valRes.value), 'varint'),
      );
    } else if (wireType === 1) {
      if (pos + 8 > b.length) return null;
      const v64 = u64LE(b, pos) ?? 0;
      pos += 8;
      nodes.push(
        makeNode(`field #${fieldNumber} (fixed64)`, baseOffset + fieldStart, pos - fieldStart, `0x${v64.toString(16).toUpperCase()}`, 'fixed64'),
      );
    } else if (wireType === 2) {
      const lenRes = readVarintWeb(b, pos);
      if (!lenRes || lenRes.value < 0 || pos + lenRes.end - pos + lenRes.value > b.length) return null;
      const dataStart = lenRes.end;
      const dataEnd = dataStart + lenRes.value;
      if (dataEnd > b.length) return null;
      const payload = b.subarray(dataStart, dataEnd);
      let display = `${payload.length} B`;
      let printable = payload.length > 0 && payload.length <= 128;
      for (let k = 0; printable && k < payload.length; k++) {
        const c = payload[k];
        if (c < 0x20 && c !== 0x09 && c !== 0x0a && c !== 0x0d) printable = false;
      }
      let children: BinaryFieldNode[] = [];
      if (printable) {
        display = `"${cleanMetaValue(decUtf8(payload))}" (${payload.length} B)`;
      } else if (depth < 3 && payload.length >= 2 && payload.length <= 4096) {
        const nested = parseProtobufNodesWeb(payload, baseOffset + dataStart, depth + 1);
        if (nested && nested.length > 0) children = nested;
      }
      pos = dataEnd;
      nodes.push(
        makeNode(`field #${fieldNumber} (bytes/msg)`, baseOffset + fieldStart, pos - fieldStart, display, 'lengthDelimited', children),
      );
    } else if (wireType === 5) {
      if (pos + 4 > b.length) return null;
      const v32 = u32LE(b, pos) ?? 0;
      pos += 4;
      nodes.push(
        makeNode(`field #${fieldNumber} (fixed32)`, baseOffset + fieldStart, pos - fieldStart, `0x${hexPad(v32, 8)}`, 'fixed32'),
      );
    } else {
      // Unsupported / invalid wire type (3, 4, 6, 7) -> not a clean Protobuf message
      return null;
    }
  }
  return pos === b.length && nodes.length > 0 ? nodes : null;
}

/**
 * Pure-TS binary structure template inspector matching native `cleardiff-hex`:
 * PE, ELF, Mach-O, PNG chunks, ZIP local headers/EOCD, PDF header/trailer, and Protobuf wire tags.
 */
export function inspectBinaryStructureBytesWeb(
  bytes: Uint8Array,
  totalFileSize?: number,
): BinaryStructureReport {
  const fileSize = totalFileSize ?? bytes.byteLength;
  if (isPeBytes(bytes)) {
    return { formatName: 'PE (Windows Portable Executable)', fileSize, nodes: parsePeStructureWeb(bytes) };
  }
  if (bytes.length >= 52 && bytes[0] === 0x7f && matchAscii(bytes, 1, 'ELF')) {
    return { formatName: 'ELF (Executable and Linkable Format)', fileSize, nodes: parseElfStructureWeb(bytes) };
  }
  if (isMachoBytes(bytes)) {
    return { formatName: 'Mach-O Binary', fileSize, nodes: parseMachoStructureWeb(bytes) };
  }
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  ) {
    return { formatName: 'PNG Image', fileSize, nodes: parsePngStructureWeb(bytes) };
  }
  if (bytes.length >= 4 && u32LE(bytes, 0) === 0x04034b50) {
    return { formatName: 'ZIP Archive', fileSize, nodes: parseZipStructureWeb(bytes) };
  }
  if (bytes.length >= 5 && matchAscii(bytes, 0, '%PDF-')) {
    return { formatName: 'PDF Document', fileSize, nodes: parsePdfStructureWeb(bytes) };
  }
  if (bytes.length >= 2 && bytes.length <= 256 * 1024) {
    const pb = parseProtobufNodesWeb(bytes, 0, 0);
    if (pb && pb.length > 0) {
      return { formatName: 'Protobuf Wire Message', fileSize, nodes: pb };
    }
  }
  const previewLen = Math.min(bytes.length, 16);
  const hexParts: string[] = [];
  for (let i = 0; i < previewLen; i++) hexParts.push(hexPad(bytes[i], 2));
  return {
    formatName: 'Unknown Binary',
    fileSize,
    nodes:
      previewLen > 0
        ? [makeNode('Header Bytes', 0, previewLen, hexParts.join(' '), 'bytes')]
        : [],
  };
}

export async function inspectBinaryStructureWeb(path: string): Promise<BinaryStructureReport> {
  const src = await openByteSourceWeb(path, true);
  const readLen = Math.min(src.size, MAX_STRUCTURE_PREFIX_BYTES);
  const bytes = readLen > 0 ? await src.read(0, readLen) : new Uint8Array();
  return inspectBinaryStructureBytesWeb(bytes, src.size);
}

// ============================================================================
// Pure-TS Hex Analysis: Checksums (CRC32/MD5/SHA-1/SHA-256), Entropy, Strings,
// Multi-Encoding Decoder (ASCII/UTF-8/UTF-16LE/GBK/EBCDIC CP037)
// ============================================================================

export interface HexChecksumReportWeb {
  path: string;
  startOffset: number;
  byteLen: number;
  crc32: string;
  md5: string;
  sha1: string;
  sha256: string;
}

export interface HexEntropyBinWeb {
  index: number;
  startOffset: number;
  length: number;
  leftEntropy: number | null;
  rightEntropy: number | null;
}

export interface HexEntropyProfileWeb {
  leftSize: number;
  rightSize: number;
  leftOverallEntropy: number;
  rightOverallEntropy: number;
  bins: HexEntropyBinWeb[];
}

export type HexStringStatusWeb = 'equal' | 'leftOnly' | 'rightOnly';

export interface HexExtractedStringWeb {
  value: string;
  encoding: string;
  status: HexStringStatusWeb;
  leftOffset: number | null;
  rightOffset: number | null;
  leftCount: number;
  rightCount: number;
}

export interface HexStringsCompareResultWeb {
  totalLeft: number;
  totalRight: number;
  equalCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  truncated: boolean;
  items: HexExtractedStringWeb[];
}

export type HexTextEncodingWeb = 'ascii' | 'utf8' | 'utf16le' | 'gbk' | 'ebcdic';

// --- Pure-TS Synchronous RFC 1321 MD5 ---

const MD5_SHIFTS = new Uint8Array([
  7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
  5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
  4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
  6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
]);

const MD5_K = (() => {
  const k = new Uint32Array(64);
  for (let i = 0; i < 64; i++) {
    k[i] = Math.floor(Math.abs(Math.sin(i + 1)) * 0x100000000) >>> 0;
  }
  return k;
})();

function wordToLeHex(w: number): string {
  const b0 = w & 0xff;
  const b1 = (w >>> 8) & 0xff;
  const b2 = (w >>> 16) & 0xff;
  const b3 = (w >>> 24) & 0xff;
  return (
    b0.toString(16).padStart(2, '0') +
    b1.toString(16).padStart(2, '0') +
    b2.toString(16).padStart(2, '0') +
    b3.toString(16).padStart(2, '0')
  );
}

function computeMd5HexSync(bytes: Uint8Array): string {
  const len = bytes.length;
  const paddedLen = ((len + 8) >>> 6) * 64 + 64;
  const buf = new Uint8Array(paddedLen);
  buf.set(bytes, 0);
  buf[len] = 0x80;

  const bitLenLo = ((len & 0x1fffffff) * 8) >>> 0;
  const bitLenHi = Math.floor(len / 0x20000000) >>> 0;
  const tail = paddedLen - 8;
  buf[tail] = bitLenLo & 0xff;
  buf[tail + 1] = (bitLenLo >>> 8) & 0xff;
  buf[tail + 2] = (bitLenLo >>> 16) & 0xff;
  buf[tail + 3] = (bitLenLo >>> 24) & 0xff;
  buf[tail + 4] = bitLenHi & 0xff;
  buf[tail + 5] = (bitLenHi >>> 8) & 0xff;
  buf[tail + 6] = (bitLenHi >>> 16) & 0xff;
  buf[tail + 7] = (bitLenHi >>> 24) & 0xff;

  let a0 = 0x67452301;
  let b0 = 0xefcdab89;
  let c0 = 0x98badcfe;
  let d0 = 0x10325476;
  const m = new Uint32Array(16);

  for (let off = 0; off < paddedLen; off += 64) {
    for (let j = 0; j < 16; j++) {
      const p = off + j * 4;
      m[j] = (buf[p] | (buf[p + 1] << 8) | (buf[p + 2] << 16) | (buf[p + 3] << 24)) >>> 0;
    }
    let a = a0;
    let b = b0;
    let c = c0;
    let d = d0;
    for (let i = 0; i < 64; i++) {
      let f: number;
      let g: number;
      if (i < 16) {
        f = (b & c) | (~b & d);
        g = i;
      } else if (i < 32) {
        f = (d & b) | (~d & c);
        g = (5 * i + 1) & 15;
      } else if (i < 48) {
        f = b ^ c ^ d;
        g = (3 * i + 5) & 15;
      } else {
        f = c ^ (b | ~d);
        g = (7 * i) & 15;
      }
      const sum = (a + f + MD5_K[i] + m[g]) >>> 0;
      const s = MD5_SHIFTS[i];
      const rot = ((sum << s) | (sum >>> (32 - s))) >>> 0;
      a = d;
      d = c;
      c = b;
      b = (b + rot) >>> 0;
    }
    a0 = (a0 + a) >>> 0;
    b0 = (b0 + b) >>> 0;
    c0 = (c0 + c) >>> 0;
    d0 = (d0 + d) >>> 0;
  }

  return wordToLeHex(a0) + wordToLeHex(b0) + wordToLeHex(c0) + wordToLeHex(d0);
}

// --- Pure-TS Synchronous FIPS 180-4 SHA-1 ---

function computeSha1HexSync(bytes: Uint8Array): string {
  const len = bytes.length;
  const paddedLen = ((len + 8) >>> 6) * 64 + 64;
  const buf = new Uint8Array(paddedLen);
  buf.set(bytes, 0);
  buf[len] = 0x80;

  const bitLenHi = Math.floor(len / 0x20000000) >>> 0;
  const bitLenLo = ((len & 0x1fffffff) * 8) >>> 0;
  const tail = paddedLen - 8;
  buf[tail] = (bitLenHi >>> 24) & 0xff;
  buf[tail + 1] = (bitLenHi >>> 16) & 0xff;
  buf[tail + 2] = (bitLenHi >>> 8) & 0xff;
  buf[tail + 3] = bitLenHi & 0xff;
  buf[tail + 4] = (bitLenLo >>> 24) & 0xff;
  buf[tail + 5] = (bitLenLo >>> 16) & 0xff;
  buf[tail + 6] = (bitLenLo >>> 8) & 0xff;
  buf[tail + 7] = bitLenLo & 0xff;

  let h0 = 0x67452301;
  let h1 = 0xefcdab89;
  let h2 = 0x98badcfe;
  let h3 = 0x10325476;
  let h4 = 0xc3d2e1f0;
  const w = new Uint32Array(80);

  for (let off = 0; off < paddedLen; off += 64) {
    for (let i = 0; i < 16; i++) {
      const p = off + i * 4;
      w[i] = ((buf[p] << 24) | (buf[p + 1] << 16) | (buf[p + 2] << 8) | buf[p + 3]) >>> 0;
    }
    for (let i = 16; i < 80; i++) {
      const x = w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16];
      w[i] = ((x << 1) | (x >>> 31)) >>> 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    for (let i = 0; i < 80; i++) {
      let f: number;
      let k: number;
      if (i < 20) {
        f = (b & c) | (~b & d);
        k = 0x5a827999;
      } else if (i < 40) {
        f = b ^ c ^ d;
        k = 0x6ed9eba1;
      } else if (i < 60) {
        f = (b & c) | (b & d) | (c & d);
        k = 0x8f1bbcdc;
      } else {
        f = b ^ c ^ d;
        k = 0xca62c1d6;
      }
      const rotA = ((a << 5) | (a >>> 27)) >>> 0;
      const temp = (rotA + f + e + k + w[i]) >>> 0;
      e = d;
      d = c;
      c = ((b << 30) | (b >>> 2)) >>> 0;
      b = a;
      a = temp;
    }
    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
  }

  return [h0, h1, h2, h3, h4].map((x) => (x >>> 0).toString(16).padStart(8, '0')).join('');
}

/**
 * Pure-TS synchronous checksum calculator (CRC32, MD5, SHA-1, SHA-256) with zero
 * platform-specific runtime dependencies.
 */
export function computeHexChecksumsWeb(
  bytes: Uint8Array,
  startOffset = 0,
  length?: number | null,
  pathLabel = '',
): HexChecksumReportWeb {
  const safeStart = Math.max(0, Math.min(bytes.length, Math.floor(Number(startOffset) || 0)));
  const safeEnd =
    length != null
      ? Math.min(bytes.length, safeStart + Math.max(0, Math.floor(Number(length) || 0)))
      : bytes.length;
  const slice = bytes.subarray(safeStart, safeEnd);

  const crc32 = (computeCrc32Web(slice) >>> 0).toString(16).padStart(8, '0');
  const md5 = computeMd5HexSync(slice);
  const sha1 = computeSha1HexSync(slice);
  const sha256Hasher = new StreamingSha256();
  sha256Hasher.update(slice);
  const sha256 = sha256Hasher.digestHex();

  return {
    path: pathLabel,
    startOffset: safeStart,
    byteLen: slice.length,
    crc32,
    md5,
    sha1,
    sha256,
  };
}

function shannonEntropyBytes(slice: Uint8Array): number {
  const n = slice.length;
  if (n === 0) return 0;
  const counts = new Uint32Array(256);
  for (let i = 0; i < n; i++) counts[slice[i]]++;
  let entropy = 0;
  for (let b = 0; b < 256; b++) {
    const c = counts[b];
    if (c === 0) continue;
    const p = c / n;
    entropy -= p * Math.log2(p);
  }
  const clamped = Math.max(0, Math.min(8, entropy));
  return Math.round(clamped * 10_000) / 10_000;
}

/**
 * Computes block-wise and overall Shannon entropy (`0.0..=8.0`) across two byte buffers.
 */
export function computeHexEntropyProfileWeb(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  numBins = 64,
): HexEntropyProfileWeb {
  const clampedBins = Math.max(8, Math.min(256, Math.floor(Number(numBins) || 64)));
  const leftOverallEntropy = shannonEntropyBytes(leftBytes);
  const rightOverallEntropy = shannonEntropyBytes(rightBytes);
  const maxSize = Math.max(leftBytes.length, rightBytes.length);

  if (maxSize === 0) {
    return {
      leftSize: 0,
      rightSize: 0,
      leftOverallEntropy: 0,
      rightOverallEntropy: 0,
      bins: [],
    };
  }

  const binSize = Math.max(1, Math.ceil(maxSize / clampedBins));
  const bins: HexEntropyBinWeb[] = [];
  for (let idx = 0; idx < clampedBins; idx++) {
    const startOffset = idx * binSize;
    if (startOffset >= maxSize) break;
    const endOffset = Math.min(maxSize, startOffset + binSize);
    const leftEntropy =
      startOffset < leftBytes.length
        ? shannonEntropyBytes(leftBytes.subarray(startOffset, Math.min(leftBytes.length, endOffset)))
        : null;
    const rightEntropy =
      startOffset < rightBytes.length
        ? shannonEntropyBytes(rightBytes.subarray(startOffset, Math.min(rightBytes.length, endOffset)))
        : null;
    bins.push({
      index: idx,
      startOffset,
      length: endOffset - startOffset,
      leftEntropy,
      rightEntropy,
    });
  }

  return {
    leftSize: leftBytes.length,
    rightSize: rightBytes.length,
    leftOverallEntropy,
    rightOverallEntropy,
    bins,
  };
}

interface ExtractedSideMapEntry {
  encoding: string;
  firstOffset: number;
  count: number;
}

function extractReadableStringsFromBytes(
  bytes: Uint8Array,
  minLen: number,
  includeUtf16le: boolean,
): { map: Map<string, ExtractedSideMapEntry>; total: number } {
  const map = new Map<string, ExtractedSideMapEntry>();
  let total = 0;
  const maxScan = Math.min(bytes.length, 32 * 1024 * 1024);

  const record = (val: string, encoding: string, offset: number) => {
    total++;
    const existing = map.get(val);
    if (existing) {
      existing.count++;
      if (offset < existing.firstOffset) existing.firstOffset = offset;
    } else {
      map.set(val, { encoding, firstOffset: offset, count: 1 });
    }
  };

  // Printable ASCII scan (0x20..=0x7E)
  let runStart = -1;
  for (let i = 0; i <= maxScan; i++) {
    const printable = i < maxScan && bytes[i] >= 0x20 && bytes[i] <= 0x7e;
    if (printable) {
      if (runStart < 0) runStart = i;
    } else if (runStart >= 0) {
      const len = i - runStart;
      if (len >= minLen) {
        const capped = Math.min(len, 1024);
        let s = '';
        for (let k = 0; k < capped; k++) s += String.fromCharCode(bytes[runStart + k]);
        record(s, 'ascii', runStart);
      }
      runStart = -1;
    }
  }

  // Optional UTF-16LE printable ASCII scan (check even & odd alignments cleanly)
  if (includeUtf16le && maxScan >= minLen * 2) {
    for (let parity = 0; parity < 2; parity++) {
      let start = -1;
      let chars = '';
      for (let i = parity; i + 1 < maxScan; i += 2) {
        const lo = bytes[i];
        const hi = bytes[i + 1];
        if (hi === 0x00 && lo >= 0x20 && lo <= 0x7e) {
          if (start < 0) {
            start = i;
            chars = '';
          }
          if (chars.length < 1024) chars += String.fromCharCode(lo);
        } else {
          if (start >= 0 && chars.length >= minLen) {
            record(chars, 'utf16le', start);
          }
          start = -1;
          chars = '';
        }
      }
      if (start >= 0 && chars.length >= minLen) {
        record(chars, 'utf16le', start);
      }
    }
  }

  return { map, total };
}

/**
 * Extracts printable ASCII and optional UTF-16LE strings from both byte buffers,
 * groups by value, and classifies `equal`, `leftOnly`, and `rightOnly`.
 */
export function extractAndCompareStringsWeb(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  minLen = 4,
  includeUtf16le = true,
  maxItems = 2000,
): HexStringsCompareResultWeb {
  const clampedMin = Math.max(3, Math.min(64, Math.floor(Number(minLen) || 4)));
  const clampedMax = Math.max(1, Math.min(50_000, Math.floor(Number(maxItems) || 2000)));

  const leftEx = extractReadableStringsFromBytes(leftBytes, clampedMin, includeUtf16le);
  const rightEx = extractReadableStringsFromBytes(rightBytes, clampedMin, includeUtf16le);

  const allValues = new Set<string>([...leftEx.map.keys(), ...rightEx.map.keys()]);
  const allItems: HexExtractedStringWeb[] = [];
  let equalCount = 0;
  let leftOnlyCount = 0;
  let rightOnlyCount = 0;

  for (const val of allValues) {
    const l = leftEx.map.get(val);
    const r = rightEx.map.get(val);
    if (l && r) {
      equalCount++;
      allItems.push({
        value: val,
        encoding: l.encoding === r.encoding ? l.encoding : l.encoding,
        status: 'equal',
        leftOffset: l.firstOffset,
        rightOffset: r.firstOffset,
        leftCount: l.count,
        rightCount: r.count,
      });
    } else if (l) {
      leftOnlyCount++;
      allItems.push({
        value: val,
        encoding: l.encoding,
        status: 'leftOnly',
        leftOffset: l.firstOffset,
        rightOffset: null,
        leftCount: l.count,
        rightCount: 0,
      });
    } else if (r) {
      rightOnlyCount++;
      allItems.push({
        value: val,
        encoding: r.encoding,
        status: 'rightOnly',
        leftOffset: null,
        rightOffset: r.firstOffset,
        leftCount: 0,
        rightCount: r.count,
      });
    }
  }

  allItems.sort((a, b) => {
    const oa = a.leftOffset ?? a.rightOffset ?? 0;
    const ob = b.leftOffset ?? b.rightOffset ?? 0;
    return oa - ob || (a.value < b.value ? -1 : a.value > b.value ? 1 : 0);
  });

  const truncated = allItems.length > clampedMax;
  return {
    totalLeft: leftEx.total,
    totalRight: rightEx.total,
    equalCount,
    leftOnlyCount,
    rightOnlyCount,
    truncated,
    items: truncated ? allItems.slice(0, clampedMax) : allItems,
  };
}

// Complete standard IBM EBCDIC CP037 (USA/Canada) 256-byte lookup table
// Control codes (0x00..0x3F, 0xFF) render as '.' for clean hex/text inspection.
const EBCDIC_CP037_TABLE: readonly string[] = [
  // 0x00..0x0F
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  // 0x10..0x1F
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  // 0x20..0x2F
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  // 0x30..0x3F
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  // 0x40..0x4F
  ' ', '\u00A0', 'â', 'ä', 'à', 'á', 'ã', 'å', 'ç', 'ñ', '¢', '.', '<', '(', '+', '|',
  // 0x50..0x5F
  '&', 'é', 'ê', 'ë', 'è', 'í', 'î', 'ï', 'ì', 'ß', '!', '$', '*', ')', ';', '¬',
  // 0x60..0x6F
  '-', '/', 'Â', 'Ä', 'À', 'Á', 'Ã', 'Å', 'Ç', 'Ñ', '¦', ',', '%', '_', '>', '?',
  // 0x70..0x7F
  'ø', 'É', 'Ê', 'Ë', 'È', 'Í', 'Î', 'Ï', 'Ì', '`', ':', '#', '@', "'", '=', '"',
  // 0x80..0x8F
  'Ø', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', '«', '»', 'ð', 'ý', 'þ', '±',
  // 0x90..0x9F
  '°', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 'ª', 'º', 'æ', '¸', 'Æ', '¤',
  // 0xA0..0xAF
  'µ', '~', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '¡', '¿', 'Ð', 'Ý', 'Þ', '®',
  // 0xB0..0xBF
  '^', '£', '¥', '·', '©', '§', '¶', '¼', '½', '¾', '[', ']', '¯', '¨', '´', '×',
  // 0xC0..0xCF
  '{', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', '\u00AD', 'ô', 'ö', 'ò', 'ó', 'õ',
  // 0xD0..0xDF
  '}', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', '¹', 'û', 'ü', 'ù', 'ú', 'ÿ',
  // 0xE0..0xEF
  '\\', '÷', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '²', 'Ô', 'Ö', 'Ò', 'Ó', 'Õ',
  // 0xF0..0xFF
  '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '³', 'Û', 'Ü', 'Ù', 'Ú', '.',
];

/**
 * Decodes raw bytes using ASCII, UTF-8, UTF-16LE, GBK/GB18030, or IBM EBCDIC CP037.
 */
export function decodeHexBytesAsTextWeb(
  bytes: Uint8Array,
  encoding: HexTextEncodingWeb,
): string {
  if (!bytes || bytes.length === 0) return '';
  if (encoding === 'ascii') {
    let out = '';
    for (let i = 0; i < bytes.length; i++) {
      const b = bytes[i];
      out += b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.';
    }
    return out;
  }
  if (encoding === 'ebcdic') {
    let out = '';
    for (let i = 0; i < bytes.length; i++) {
      out += EBCDIC_CP037_TABLE[bytes[i]] ?? '.';
    }
    return out;
  }
  if (encoding === 'utf16le') {
    const evenLen = bytes.length & ~1;
    if (evenLen === 0) return '';
    try {
      return new TextDecoder('utf-16le', { fatal: false }).decode(bytes.subarray(0, evenLen));
    } catch {
      let out = '';
      for (let i = 0; i + 1 < evenLen; i += 2) {
        out += String.fromCharCode(bytes[i] | (bytes[i + 1] << 8));
      }
      return out;
    }
  }
  if (encoding === 'gbk') {
    for (const label of ['gbk', 'gb18030']) {
      try {
        return new TextDecoder(label, { fatal: false }).decode(bytes);
      } catch {
        // try next fallback label
      }
    }
    return decUtf8(bytes);
  }
  // default: utf8
  try {
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
  } catch {
    return decUtf8(bytes);
  }
}

// ============================================================================
// Pure-TS Perceptual Image SSIM & PSNR + Self-Contained Image Diff HTML Report
// ============================================================================

export interface ImageSsimPsnrWeb {
  ssim: number;
  psnrDb: number | null;
}

/**
 * Computes Mean Structural Similarity Index (SSIM, `0.0..=1.0`, 4 decimals) using
 * 8x8 non-overlapping Rec.709 luminance blocks and Peak Signal-to-Noise Ratio (PSNR,
 * dB rounded to 2 decimals, `null` when identical / MSE == 0).
 */
export function computeImageSsimPsnrWeb(
  leftRgba: Uint8ClampedArray | Uint8Array,
  rightRgba: Uint8ClampedArray | Uint8Array,
  width: number,
  height: number,
): ImageSsimPsnrWeb {
  const w = Math.floor(Number(width) || 0);
  const h = Math.floor(Number(height) || 0);
  if (w <= 0 || h <= 0) {
    return { ssim: 1.0, psnrDb: null };
  }
  const pixelCount = w * h;
  if (leftRgba.length < pixelCount * 4 || rightRgba.length < pixelCount * 4) {
    return { ssim: 0, psnrDb: 0 };
  }

  // Pass 1: RGB MSE for PSNR
  let sumSq = 0;
  for (let i = 0; i < pixelCount * 4; i += 4) {
    const dr = leftRgba[i] - rightRgba[i];
    const dg = leftRgba[i + 1] - rightRgba[i + 1];
    const db = leftRgba[i + 2] - rightRgba[i + 2];
    sumSq += dr * dr + dg * dg + db * db;
  }

  if (sumSq === 0) {
    return { ssim: 1.0, psnrDb: null };
  }

  const mse = sumSq / (pixelCount * 3);
  const psnrRaw = 10 * Math.log10((255 * 255) / mse);
  const psnrDb = Math.round(psnrRaw * 100) / 100;

  // Pass 2: 8x8 non-overlapping Rec.709 luma block SSIM
  const C1 = 6.5025; // (0.01 * 255)^2
  const C2 = 58.5225; // (0.03 * 255)^2
  const blockSize = 8;
  let ssimSum = 0;
  let blockCount = 0;

  for (let by = 0; by < h; by += blockSize) {
    const yEnd = Math.min(h, by + blockSize);
    for (let bx = 0; bx < w; bx += blockSize) {
      const xEnd = Math.min(w, bx + blockSize);
      const n = (xEnd - bx) * (yEnd - by);
      let sumX = 0;
      let sumY = 0;
      let sumXX = 0;
      let sumYY = 0;
      let sumXY = 0;

      for (let y = by; y < yEnd; y++) {
        let idx = (y * w + bx) * 4;
        for (let x = bx; x < xEnd; x++) {
          const lx =
            0.2126 * leftRgba[idx] + 0.7152 * leftRgba[idx + 1] + 0.0722 * leftRgba[idx + 2];
          const ry =
            0.2126 * rightRgba[idx] + 0.7152 * rightRgba[idx + 1] + 0.0722 * rightRgba[idx + 2];
          sumX += lx;
          sumY += ry;
          sumXX += lx * lx;
          sumYY += ry * ry;
          sumXY += lx * ry;
          idx += 4;
        }
      }

      const muX = sumX / n;
      const muY = sumY / n;
      const varX = Math.max(0, sumXX / n - muX * muX);
      const varY = Math.max(0, sumYY / n - muY * muY);
      const covXY = sumXY / n - muX * muY;

      const num = (2 * muX * muY + C1) * (2 * covXY + C2);
      const den = (muX * muX + muY * muY + C1) * (varX + varY + C2);
      ssimSum += den > 0 ? num / den : 1.0;
      blockCount++;
    }
  }

  const meanSsim = blockCount > 0 ? ssimSum / blockCount : 1.0;
  const clamped = Math.max(0, Math.min(1, meanSsim));
  const ssim = Math.round(clamped * 10_000) / 10_000;

  return { ssim, psnrDb };
}

interface ImageReportLabels {
  title: string;
  identical: string;
  different: string;
  dimensions: string;
  mismatchedPixels: string;
  ssim: string;
  psnr: string;
  maxDelta: string;
  diffBbox: string;
  ignoredColors: string;
  leftImage: string;
  rightImage: string;
  diffOverlay: string;
  metadataHeading: string;
  colField: string;
  colLeft: string;
  colRight: string;
  noneLabel: string;
}

const IMAGE_REPORT_LABELS: Partial<Record<ReportLocaleCode, Partial<ImageReportLabels>>> & {
  en: ImageReportLabels;
} = {
  en: {
    title: 'ClearDiff Image Comparison Report',
    identical: 'Identical',
    different: 'Different',
    dimensions: 'Dimensions',
    mismatchedPixels: 'Mismatched Pixels',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Max Channel Delta',
    diffBbox: 'Diff Bounding Box',
    ignoredColors: 'Ignored Replaced Colors',
    leftImage: 'Left Image',
    rightImage: 'Right Image',
    diffOverlay: 'Diff Overlay',
    metadataHeading: 'Metadata & EXIF Comparison',
    colField: 'Field',
    colLeft: 'Left',
    colRight: 'Right',
    noneLabel: 'None',
  },
  'zh-CN': {
    title: 'ClearDiff 图片对比报告',
    identical: '完全一致',
    different: '存在差异',
    dimensions: '图像尺寸',
    mismatchedPixels: '差异像素',
    ssim: '结构相似度 (SSIM)',
    psnr: '峰值信噪比 (PSNR)',
    maxDelta: '最大通道差值',
    diffBbox: '差异包围盒',
    ignoredColors: '忽略替换色像素',
    leftImage: '左侧图片',
    rightImage: '右侧图片',
    diffOverlay: '差异叠加图',
    metadataHeading: '元数据与 EXIF 对比',
    colField: '属性',
    colLeft: '左侧',
    colRight: '右侧',
    noneLabel: '无',
  },
  'zh-TW': {
    title: 'ClearDiff 圖片比對報告',
    identical: '完全一致',
    different: '存在差異',
    dimensions: '影像尺寸',
    mismatchedPixels: '差異像素',
    ssim: '結構相似度 (SSIM)',
    psnr: '峰值信噪比 (PSNR)',
    maxDelta: '最大色版差值',
    diffBbox: '差異邊界框',
    ignoredColors: '忽略替換色像素',
    leftImage: '左側圖片',
    rightImage: '右側圖片',
    diffOverlay: '差異疊加圖',
    metadataHeading: '中繼資料與 EXIF 比對',
    colField: '欄位',
    colLeft: '左側',
    colRight: '右側',
    noneLabel: '無',
  },
  ja: {
    title: 'ClearDiff 画像比較レポート',
    identical: '一致',
    different: '差分あり',
    dimensions: '解像度',
    mismatchedPixels: '差分ピクセル',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: '最大チャネル差',
    diffBbox: '差分領域',
    ignoredColors: '無視された置換色',
    leftImage: '左画像',
    rightImage: '右画像',
    diffOverlay: '差分オーバーレイ',
    metadataHeading: 'メタデータ・EXIF 比較',
    colField: '項目',
    colLeft: '左',
    colRight: '右',
    noneLabel: 'なし',
  },
  ko: {
    title: 'ClearDiff 이미지 비교 보고서',
    identical: '동일함',
    different: '차이 있음',
    dimensions: '해상도',
    mismatchedPixels: '불일치 픽셀',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: '최대 채널 차이',
    diffBbox: '차이 영역',
    ignoredColors: '무시된 치환 색상',
    leftImage: '왼쪽 이미지',
    rightImage: '오른쪽 이미지',
    diffOverlay: '차이 오버레이',
    metadataHeading: '메타데이터 및 EXIF 비교',
    colField: '항목',
    colLeft: '왼쪽',
    colRight: '오른쪽',
    noneLabel: '없음',
  },
  de: {
    title: 'ClearDiff Bildvergleichsbericht',
    identical: 'Identisch',
    different: 'Unterschiedlich',
    dimensions: 'Abmessungen',
    mismatchedPixels: 'Abweichende Pixel',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Max. Kanaldifferenz',
    diffBbox: 'Differenzbereich',
    ignoredColors: 'Ignorierte Ersatzfarben',
    leftImage: 'Linkes Bild',
    rightImage: 'Rechtes Bild',
    diffOverlay: 'Differenzansicht',
    metadataHeading: 'Metadaten- & EXIF-Vergleich',
    colField: 'Feld',
    colLeft: 'Links',
    colRight: 'Rechts',
    noneLabel: 'Keine',
  },
  fr: {
    title: 'Rapport de comparaison d’images ClearDiff',
    identical: 'Identiques',
    different: 'Différentes',
    dimensions: 'Dimensions',
    mismatchedPixels: 'Pixels différents',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Écart maximal',
    diffBbox: 'Zone de différence',
    ignoredColors: 'Couleurs remplacées ignorées',
    leftImage: 'Image gauche',
    rightImage: 'Image droite',
    diffOverlay: 'Superposition des différences',
    metadataHeading: 'Comparaison métadonnées et EXIF',
    colField: 'Champ',
    colLeft: 'Gauche',
    colRight: 'Droite',
    noneLabel: 'Aucun',
  },
  es: {
    title: 'Informe de comparación de imágenes ClearDiff',
    identical: 'Idénticas',
    different: 'Diferentes',
    dimensions: 'Dimensiones',
    mismatchedPixels: 'Píxeles distintos',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Delta máx. de canal',
    diffBbox: 'Área de diferencia',
    ignoredColors: 'Colores reemplazados ignorados',
    leftImage: 'Imagen izquierda',
    rightImage: 'Imagen derecha',
    diffOverlay: 'Superposición de diferencias',
    metadataHeading: 'Comparación de metadatos y EXIF',
    colField: 'Campo',
    colLeft: 'Izquierda',
    colRight: 'Derecha',
    noneLabel: 'Ninguno',
  },
  pt: {
    title: 'Relatório de Comparação de Imagens ClearDiff',
    identical: 'Idênticas',
    different: 'Diferentes',
    dimensions: 'Dimensões',
    mismatchedPixels: 'Pixels divergentes',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Delta máx. de canal',
    diffBbox: 'Caixa delimitadora',
    ignoredColors: 'Cores substituídas ignoradas',
    leftImage: 'Imagem esquerda',
    rightImage: 'Imagem direita',
    diffOverlay: 'Sobreposição de diferenças',
    metadataHeading: 'Comparação de Metadados e EXIF',
    colField: 'Campo',
    colLeft: 'Esquerda',
    colRight: 'Direita',
    noneLabel: 'Nenhum',
  },
  ru: {
    title: 'Отчёт сравнения изображений ClearDiff',
    identical: 'Идентичны',
    different: 'Различаются',
    dimensions: 'Размеры',
    mismatchedPixels: 'Различающиеся пиксели',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Макс. разница канала',
    diffBbox: 'Область различий',
    ignoredColors: 'Пропущенные замены цветов',
    leftImage: 'Левое изображение',
    rightImage: 'Правое изображение',
    diffOverlay: 'Карта различий',
    metadataHeading: 'Сравнение метаданных и EXIF',
    colField: 'Поле',
    colLeft: 'Слева',
    colRight: 'Справа',
    noneLabel: 'Нет',
  },
  it: {
    title: 'Report confronto immagini ClearDiff',
    identical: 'Identiche',
    different: 'Diverse',
    dimensions: 'Dimensioni',
    mismatchedPixels: 'Pixel diversi',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Delta max canale',
    diffBbox: 'Area differenze',
    ignoredColors: 'Colori sostituiti ignorati',
    leftImage: 'Immagine sinistra',
    rightImage: 'Immagine destra',
    diffOverlay: 'Mappa differenze',
    metadataHeading: 'Confronto metadati ed EXIF',
    colField: 'Campo',
    colLeft: 'Sinistra',
    colRight: 'Destra',
    noneLabel: 'Nessuno',
  },
  nl: {
    title: 'ClearDiff Afbeeldingsvergelijkingsrapport',
    identical: 'Identiek',
    different: 'Verschillend',
    dimensions: 'Afmetingen',
    mismatchedPixels: 'Afwijkende pixels',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Max. kanaalverschil',
    diffBbox: 'Verschilgebied',
    ignoredColors: 'Genegeerde vervangingskleuren',
    leftImage: 'Linkerafbeelding',
    rightImage: 'Rechterafbeelding',
    diffOverlay: 'Verschiloverlay',
    metadataHeading: 'Metadata & EXIF vergelijking',
    colField: 'Veld',
    colLeft: 'Links',
    colRight: 'Rechts',
    noneLabel: 'Geen',
  },
  tr: {
    title: 'ClearDiff Görsel Karşılaştırma Raporu',
    identical: 'Aynı',
    different: 'Farklı',
    dimensions: 'Boyutlar',
    mismatchedPixels: 'Farklı Pikseller',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Maks. Kanal Farkı',
    diffBbox: 'Fark Alanı',
    ignoredColors: 'Yoksayılan Değiştirilmiş Renkler',
    leftImage: 'Sol Görsel',
    rightImage: 'Sağ Görsel',
    diffOverlay: 'Fark Katmanı',
    metadataHeading: 'Meta Veri ve EXIF Karşılaştırması',
    colField: 'Alan',
    colLeft: 'Sol',
    colRight: 'Sağ',
    noneLabel: 'Yok',
  },
  id: {
    title: 'Laporan Perbandingan Gambar ClearDiff',
    identical: 'Identik',
    different: 'Berbeda',
    dimensions: 'Dimensi',
    mismatchedPixels: 'Piksel Berbeda',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Delta Kanal Maks.',
    diffBbox: 'Area Perbedaan',
    ignoredColors: 'Warna Pengganti Diabaikan',
    leftImage: 'Gambar Kiri',
    rightImage: 'Gambar Kanan',
    diffOverlay: 'Overlay Perbedaan',
    metadataHeading: 'Perbandingan Metadata & EXIF',
    colField: 'Bidang',
    colLeft: 'Kiri',
    colRight: 'Kanan',
    noneLabel: 'Tidak ada',
  },
  vi: {
    title: 'Báo cáo so sánh hình ảnh ClearDiff',
    identical: 'Giống hệt',
    different: 'Có khác biệt',
    dimensions: 'Kích thước',
    mismatchedPixels: 'Điểm ảnh khác biệt',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'Độ lệch kênh tối đa',
    diffBbox: 'Vùng khác biệt',
    ignoredColors: 'Màu thay thế bỏ qua',
    leftImage: 'Ảnh trái',
    rightImage: 'Ảnh phải',
    diffOverlay: 'Lớp phủ khác biệt',
    metadataHeading: 'So sánh siêu dữ liệu & EXIF',
    colField: 'Trường',
    colLeft: 'Trái',
    colRight: 'Phải',
    noneLabel: 'Không',
  },
  ar: {
    title: 'تقرير مقارنة الصور ClearDiff',
    identical: 'متطابقتان',
    different: 'مختلفتان',
    dimensions: 'الأبعاد',
    mismatchedPixels: 'البكسلات المختلفة',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'أقصى فرق قناة',
    diffBbox: 'نطاق الاختلاف',
    ignoredColors: 'الألوان المستبدلة المتجاهلة',
    leftImage: 'الصورة اليسرى',
    rightImage: 'الصورة اليمنى',
    diffOverlay: 'طبقة الاختلاف',
    metadataHeading: 'مقارنة البيانات الوصفية و EXIF',
    colField: 'الحقل',
    colLeft: 'اليسار',
    colRight: 'اليمين',
    noneLabel: 'لا يوجد',
  },
  hi: {
    title: 'ClearDiff छवि तुलना रिपोर्ट',
    identical: 'समान',
    different: 'भिन्न',
    dimensions: 'आयाम',
    mismatchedPixels: 'असंगत पिक्सेल',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'अधिकतम चैनल अंतर',
    diffBbox: 'अंतर सीमा बॉक्स',
    ignoredColors: 'अनदेखे प्रतिस्थापित रंग',
    leftImage: 'बाईं छवि',
    rightImage: 'दाईं छवि',
    diffOverlay: 'अंतर ओवरले',
    metadataHeading: 'मेटाडेटा और EXIF तुलना',
    colField: 'फ़ील्ड',
    colLeft: 'बायाँ',
    colRight: 'दायाँ',
    noneLabel: 'कोई नहीं',
  },
  bn: {
    title: 'ClearDiff ইমেজ তুলনা রিপোর্ট',
    identical: 'অভিন্ন',
    different: 'ভিন্ন',
    dimensions: 'মাত্রা',
    mismatchedPixels: 'অমিল পিক্সেল',
    ssim: 'SSIM',
    psnr: 'PSNR',
    maxDelta: 'সর্বোচ্চ চ্যানেল পার্থক্য',
    diffBbox: 'পার্থক্য অঞ্চল',
    ignoredColors: 'উপেক্ষিত প্রতিস্থাপিত রঙ',
    leftImage: 'বাম ছবি',
    rightImage: 'ডান ছবি',
    diffOverlay: 'পার্থক্য ওভারলে',
    metadataHeading: 'মেটাডেটা এবং EXIF তুলনা',
    colField: 'ক্ষেত্র',
    colLeft: 'বাম',
    colRight: 'ডান',
    noneLabel: 'নেই',
  },
};

export interface ImageCompareResultForReportWeb extends ImageCompareResult {
  stats: ImageCompareResult['stats'] & {
    ssim?: number | null;
    psnrDb?: number | null;
  };
}

/**
 * Generates a self-contained, print-friendly, XSS-safe single-file HTML Image Diff report
 * embedding metrics (SSIM, PSNR, mismatched pixels, bounding box), 3-up image cards,
 * and optional side-by-side Metadata/EXIF table.
 */
export function exportImageDiffHtmlWeb(
  result: ImageCompareResultForReportWeb,
  metadata?: ImageMetadataCompare | null,
  locale?: string,
): string {
  const resolved = resolveReportLocaleWeb(locale);
  const lbl = pickLocaleStrings(IMAGE_REPORT_LABELS, resolved.code);
  const stats = result.stats;
  const badgeClass = stats.identical ? 'badge-same' : 'badge-diff';
  const badgeText = stats.identical ? lbl.identical : lbl.different;

  const leftDims = `${result.left.width} × ${result.left.height}`;
  const rightDims = `${result.right.width} × ${result.right.height}`;
  const dimsText = stats.sameDimensions ? leftDims : `${leftDims} / ${rightDims}`;
  const mismatchText = `${stats.mismatchedPixels.toLocaleString('en-US')} (${stats.mismatchPercent.toFixed(2)}%)`;
  const ssimText =
    typeof stats.ssim === 'number' && Number.isFinite(stats.ssim)
      ? `${(stats.ssim * 100).toFixed(2)}% (${stats.ssim.toFixed(4)})`
      : '—';
  const psnrText =
    stats.psnrDb == null
      ? stats.identical
        ? '∞ dB'
        : '—'
      : `${Number(stats.psnrDb).toFixed(2)} dB`;
  const bboxText = stats.diffBbox
    ? `(${stats.diffBbox.x}, ${stats.diffBbox.y}) ${stats.diffBbox.width}×${stats.diffBbox.height}`
    : lbl.noneLabel;
  const ignoredText = String(stats.ignoredReplacedPixels ?? 0);

  const safeLeftUrl = sanitizeImageDataUrlWeb(result.left.dataUrl);
  const safeRightUrl = sanitizeImageDataUrlWeb(result.right.dataUrl);
  const safeDiffUrl = sanitizeImageDataUrlWeb(result.diffDataUrl);

  const renderImgCard = (heading: string, sub: string, url: string) => {
    const imgTag = url
      ? `<img src="${escapeHtmlWeb(url)}" alt="${escapeHtmlWeb(heading)}">`
      : `<div class="img-empty">${escapeHtmlWeb(lbl.noneLabel)}</div>`;
    return `<figure class="img-card"><figcaption><strong>${escapeHtmlWeb(heading)}</strong><span class="img-sub">${escapeHtmlWeb(sub)}</span></figcaption><div class="img-stage">${imgTag}</div></figure>`;
  };

  let metaSection = '';
  if (metadata && Array.isArray(metadata.rows) && metadata.rows.length > 0) {
    const rowsHtml = metadata.rows
      .map(
        (row) =>
          `<tr class="${row.differs ? 'meta-diff' : ''}"><td>${escapeHtmlWeb(row.label)}</td><td>${escapeHtmlWeb(row.left ?? '')}</td><td>${escapeHtmlWeb(row.right ?? '')}</td></tr>`,
      )
      .join('\n');
    metaSection = `<section class="meta-sec"><h2>${escapeHtmlWeb(lbl.metadataHeading)}</h2><table><thead><tr><th>${escapeHtmlWeb(lbl.colField)}</th><th>${escapeHtmlWeb(lbl.colLeft)}</th><th>${escapeHtmlWeb(lbl.colRight)}</th></tr></thead><tbody>${rowsHtml}</tbody></table></section>`;
  }

  return `<!DOCTYPE html>
<html lang="${resolved.htmlLang}" dir="${resolved.htmlDir}">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtmlWeb(lbl.title)}</title>
<style>
:root{--bg:#f8fafc;--card:#ffffff;--ink:#0f172a;--muted:#64748b;--border:#e2e8f0;--same-bg:#dcfce7;--same-ink:#166534;--diff-bg:#fee2e2;--diff-ink:#991b1b;--meta-diff:#fff7ed}
@media (prefers-color-scheme:dark){:root{--bg:#111318;--card:#181b22;--ink:#e2e8f0;--muted:#94a3b8;--border:#2b3040;--same-bg:rgba(34,197,94,.2);--same-ink:#86efac;--diff-bg:rgba(239,68,68,.2);--diff-ink:#fca5a5;--meta-diff:rgba(245,158,11,.14)}}
*{box-sizing:border-box}
body{margin:0;padding:24px;background:var(--bg);color:var(--ink);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;line-height:1.5}
.wrap{max-width:1200px;margin:0 auto}
header{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:20px 24px;margin-bottom:16px}
.head-top{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;margin-bottom:12px}
h1{margin:0;font-size:20px}
.badge{padding:4px 12px;border-radius:999px;font-size:12.5px;font-weight:700}
.badge-same{background:var(--same-bg);color:var(--same-ink)}
.badge-diff{background:var(--diff-bg);color:var(--diff-ink)}
.paths{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:6px 16px;font-size:13px;color:var(--muted);margin-bottom:14px}
.paths strong{color:var(--ink)}
.metrics{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:10px}
.metric{padding:10px 12px;border:1px solid var(--border);border-radius:8px;background:var(--bg)}
.metric-val{font-size:15px;font-weight:700;word-break:break-word}
.metric-lbl{font-size:12px;color:var(--muted)}
.img-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:14px;margin-bottom:16px}
.img-card{margin:0;background:var(--card);border:1px solid var(--border);border-radius:10px;overflow:hidden;break-inside:avoid}
.img-card figcaption{padding:10px 14px;border-bottom:1px solid var(--border);display:flex;flex-direction:column;gap:2px;font-size:13px}
.img-sub{font-size:11.5px;color:var(--muted);word-break:break-all}
.img-stage{padding:12px;display:flex;align-items:center;justify-content:center;min-height:180px;background:repeating-conic-gradient(rgba(148,163,184,.14) 0% 25%,transparent 0% 50%) 50%/16px 16px}
.img-stage img{max-width:100%;max-height:420px;object-fit:contain;border-radius:4px}
.img-empty{color:var(--muted);font-size:13px}
.meta-sec{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:18px 20px;break-inside:avoid}
.meta-sec h2{margin:0 0 12px 0;font-size:16px}
table{width:100%;border-collapse:collapse;font-size:12.5px}
th,td{border:1px solid var(--border);padding:6px 10px;text-align:left;vertical-align:top;word-break:break-word}
th{background:var(--bg)}
tr.meta-diff td{background:var(--meta-diff);font-weight:600}
@media print{body{background:#fff;color:#000;padding:0}header,.img-card,.meta-sec{border-color:#cbd5e1}}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div class="head-top">
      <h1>${escapeHtmlWeb(lbl.title)}</h1>
      <span class="badge ${badgeClass}">${escapeHtmlWeb(badgeText)}</span>
    </div>
    <div class="paths">
      <div><strong>${escapeHtmlWeb(lbl.leftImage)}:</strong> ${escapeHtmlWeb(result.left.path)} (${escapeHtmlWeb(result.left.format)}, ${escapeHtmlWeb(formatBytesCompactWeb(result.left.fileSize))})</div>
      <div><strong>${escapeHtmlWeb(lbl.rightImage)}:</strong> ${escapeHtmlWeb(result.right.path)} (${escapeHtmlWeb(result.right.format)}, ${escapeHtmlWeb(formatBytesCompactWeb(result.right.fileSize))})</div>
    </div>
    <div class="metrics">
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(dimsText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.dimensions)}</div></div>
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(mismatchText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.mismatchedPixels)}</div></div>
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(ssimText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.ssim)}</div></div>
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(psnrText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.psnr)}</div></div>
      <div class="metric"><div class="metric-val">${stats.maxChannelDelta}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.maxDelta)}</div></div>
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(bboxText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.diffBbox)}</div></div>
      <div class="metric"><div class="metric-val">${escapeHtmlWeb(ignoredText)}</div><div class="metric-lbl">${escapeHtmlWeb(lbl.ignoredColors)}</div></div>
    </div>
  </header>
  <section class="img-grid">
    ${renderImgCard(lbl.leftImage, `${leftDims} · ${result.left.format}`, safeLeftUrl)}
    ${renderImgCard(lbl.rightImage, `${rightDims} · ${result.right.format}`, safeRightUrl)}
    ${renderImgCard(lbl.diffOverlay, mismatchText, safeDiffUrl)}
  </section>
  ${metaSection}
</div>
</body>
</html>`;
}

export {
  applyBinaryPatchWeb,
  compareAudioWaveformsWeb,
  compareDecodedAudioWeb,
  compareHexThreeWayWeb,
  decodeAiffBytesWeb,
  decodeIeeeExtended80Web,
  decodeWavBytesWeb,
  disassembleHexSliceWeb,
  exportBinaryPatchWeb,
  exportHexSliceAsCodeWeb,
  findHexRegexAsciiWeb,
  findHexWildcardPatternWeb,
  inspectHexExtendedTypesWeb,
  MAX_EXPORT_SLICE_BYTES_WEB,
  MAX_HEX_PATTERN_MATCHES_WEB,
  MAX_HEX_PATTERN_SCAN_BYTES_WEB,
  MAX_WILDCARD_PATTERN_BYTES_WEB,
  mergeHexThreeWayBytesWeb,
  parseBinaryCustomTemplateWeb,
  parseWildcardHexPatternWeb,
  type AudioDiffRegionWeb,
  type AudioWaveformBinWeb,
  type AudioWaveformCompareResultWeb,
  type AudioWaveformMetaWeb,
  type BinaryPatchApplyResultWeb,
  type BinaryPatchExportResultWeb,
  type BinaryPatchFormatWeb,
  type DecodedAudioWeb,
  type DisasmArchWeb,
  type DisasmInstructionWeb,
  type HexCodeSnippetFormatWeb,
  type HexExtendedInspectorWeb,
  type HexPatternSearchResultWeb,
  type HexThreeWayByteStatusWeb,
  type HexThreeWayConflictPolicyWeb,
  type HexThreeWayMergeBytesResultWeb,
  type HexThreeWayPageWeb,
  type HexWildcardMatchWeb,
} from './hexProWeb';

export {
  compareDocumentStructuresWeb,
  inspectDocumentStructureTextWeb,
  type DocumentHeadingWeb,
  type DocumentMetricDiffWeb,
  type DocumentStructureCompareWeb,
  type DocumentStructureInfoWeb,
} from './textDiffAlgo';

// ============================================================================
// Batch Visual Image Regression Gallery HTML Report Exporter (v1.13.0)
// ============================================================================

export type ImageGalleryItemStatusWeb =
  | 'identical'
  | 'different'
  | 'leftOnly'
  | 'rightOnly'
  | 'error';

export interface ImageGalleryItemWeb {
  relPath: string;
  leftPath?: string | null;
  rightPath?: string | null;
  status: ImageGalleryItemStatusWeb;
  leftWidth?: number | null;
  leftHeight?: number | null;
  rightWidth?: number | null;
  rightHeight?: number | null;
  mismatchPercent: number;
  ssim?: number | null;
  psnrDb?: number | null;
  leftThumbUrl?: string | null;
  rightThumbUrl?: string | null;
  diffThumbUrl?: string | null;
  error?: string | null;
}

export interface ImageGalleryReportWeb {
  leftDir: string;
  rightDir: string;
  totalItems: number;
  identicalCount: number;
  differentCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  errorCount: number;
  truncated: boolean;
  avgSsim?: number | null;
  items: ImageGalleryItemWeb[];
}

interface ImageGalleryHtmlLabelsWeb {
  title: string;
  leftDir: string;
  rightDir: string;
  metricTotal: string;
  metricDifferent: string;
  metricIdentical: string;
  metricOrphans: string;
  metricAvgSsim: string;
  metricErrors: string;
  filterAll: string;
  filterDifferent: string;
  filterIdentical: string;
  filterOrphans: string;
  filterErrors: string;
  statusIdentical: string;
  statusDifferent: string;
  statusLeftOnly: string;
  statusRightOnly: string;
  statusError: string;
  colLeft: string;
  colDiff: string;
  colRight: string;
  pillMismatch: string;
  pillSsim: string;
  pillPsnr: string;
  truncatedNotice: string;
  noPreview: string;
  missingSide: string;
  zoomHint: string;
  emptyGallery: string;
  footerNote: string;
}

const IMAGE_GALLERY_HTML_LABELS_WEB: Partial<
  Record<ReportLocaleCode, Partial<ImageGalleryHtmlLabelsWeb>>
> & { en: ImageGalleryHtmlLabelsWeb } = {
  en: {
    title: 'ClearDiff Visual Regression Gallery Report',
    leftDir: 'Left Folder',
    rightDir: 'Right Folder',
    metricTotal: 'Total Images',
    metricDifferent: 'Different',
    metricIdentical: 'Identical',
    metricOrphans: 'Orphans',
    metricAvgSsim: 'Avg SSIM',
    metricErrors: 'Errors',
    filterAll: 'All',
    filterDifferent: 'Different',
    filterIdentical: 'Identical',
    filterOrphans: 'Orphans',
    filterErrors: 'Errors',
    statusIdentical: 'Identical',
    statusDifferent: 'Different',
    statusLeftOnly: 'Left Only',
    statusRightOnly: 'Right Only',
    statusError: 'Error',
    colLeft: 'Left',
    colDiff: 'Diff Overlay',
    colRight: 'Right',
    pillMismatch: 'Mismatch',
    pillSsim: 'SSIM',
    pillPsnr: 'PSNR',
    truncatedNotice: 'Batch limit reached — gallery results truncated',
    noPreview: 'No preview',
    missingSide: 'Absent on this side',
    zoomHint: 'Click thumbnail to zoom',
    emptyGallery: 'No comparable image files were found in either folder.',
    footerNote: 'Generated by ClearDiff · Self-contained visual regression gallery report',
  },
  'zh-CN': {
    title: 'ClearDiff 批量视觉回归画廊报告',
    leftDir: '左侧目录',
    rightDir: '右侧目录',
    metricTotal: '图片总数',
    metricDifferent: '存在差异',
    metricIdentical: '完全一致',
    metricOrphans: '单侧独有',
    metricAvgSsim: '平均 SSIM',
    metricErrors: '读取失败',
    filterAll: '全部',
    filterDifferent: '仅看差异',
    filterIdentical: '完全一致',
    filterOrphans: '单侧独有',
    filterErrors: '异常',
    statusIdentical: '完全一致',
    statusDifferent: '存在差异',
    statusLeftOnly: '仅左侧',
    statusRightOnly: '仅右侧',
    statusError: '异常',
    colLeft: '左侧原图',
    colDiff: '差异叠层',
    colRight: '右侧新图',
    pillMismatch: '差异率',
    truncatedNotice: '已达批量扫描上限，结果已截断',
    noPreview: '暂无预览',
    missingSide: '该侧不存在',
    zoomHint: '点击缩略图放大查看',
    emptyGallery: '两侧目录中未发现可对比的图片文件。',
    footerNote: '由 ClearDiff 生成 · 独立自包含视觉回归画廊报告',
  },
  'zh-TW': {
    title: 'ClearDiff 批次視覺回歸圖庫報告',
    leftDir: '左側資料夾',
    rightDir: '右側資料夾',
    metricTotal: '圖片總數',
    metricDifferent: '存在差異',
    metricIdentical: '完全一致',
    metricOrphans: '單側獨有',
    metricAvgSsim: '平均 SSIM',
    metricErrors: '讀取失敗',
    filterAll: '全部',
    filterDifferent: '僅看差異',
    filterIdentical: '完全一致',
    filterOrphans: '單側獨有',
    filterErrors: '異常',
    statusIdentical: '完全一致',
    statusDifferent: '存在差異',
    statusLeftOnly: '僅左側',
    statusRightOnly: '僅右側',
    statusError: '異常',
    colLeft: '左側原圖',
    colDiff: '差異疊層',
    colRight: '右側新圖',
    pillMismatch: '差異率',
    truncatedNotice: '已達批次掃描上限，結果已截斷',
    noPreview: '暫無預覽',
    missingSide: '該側不存在',
    zoomHint: '點擊縮圖放大檢視',
    emptyGallery: '兩側資料夾中未發現可比對的圖片檔案。',
    footerNote: '由 ClearDiff 產生 · 獨立自包含視覺回歸圖庫報告',
  },
  ja: {
    title: 'ClearDiff ビジュアル回帰ギャラリーレポート',
    leftDir: '左フォルダ',
    rightDir: '右フォルダ',
    metricTotal: '画像総数',
    metricDifferent: '差分あり',
    metricIdentical: '一致',
    metricOrphans: '片側のみ',
    metricAvgSsim: '平均 SSIM',
    metricErrors: 'エラー',
    filterAll: 'すべて',
    filterDifferent: '差分あり',
    filterIdentical: '一致',
    filterOrphans: '片側のみ',
    filterErrors: 'エラー',
    statusIdentical: '一致',
    statusDifferent: '差分あり',
    statusLeftOnly: '左のみ',
    statusRightOnly: '右のみ',
    statusError: 'エラー',
    colLeft: '左側',
    colDiff: '差分オーバーレイ',
    colRight: '右側',
    pillMismatch: '差分率',
    truncatedNotice: '上限に達したため結果が一部省略されています',
    noPreview: 'プレビューなし',
    missingSide: 'この側には存在しません',
    zoomHint: 'クリックで拡大',
    emptyGallery: '比較対象の画像ファイルが見つかりませんでした。',
    footerNote: 'ClearDiff で生成 · スタンドアロン視覚回帰レポート',
  },
  ko: {
    title: 'ClearDiff 시각적 회귀 갤러리 보고서',
    leftDir: '왼쪽 폴더',
    rightDir: '오른쪽 폴더',
    metricTotal: '전체 이미지',
    metricDifferent: '차이 있음',
    metricIdentical: '동일함',
    metricOrphans: '한쪽만 존재',
    metricAvgSsim: '평균 SSIM',
    metricErrors: '오류',
    filterAll: '전체',
    filterDifferent: '차이 있음',
    filterIdentical: '동일함',
    filterOrphans: '단측 항목',
    filterErrors: '오류',
    statusIdentical: '동일함',
    statusDifferent: '차이 있음',
    statusLeftOnly: '왼쪽만',
    statusRightOnly: '오른쪽만',
    statusError: '오류',
    colLeft: '왼쪽',
    colDiff: '차이 오버레이',
    colRight: '오른쪽',
    pillMismatch: '불일치',
    truncatedNotice: '최대 이미지 수에 도달하여 결과가 잘렸습니다',
    noPreview: '미리보기 없음',
    missingSide: '이 측면에 없음',
    zoomHint: '클릭하여 확대',
    emptyGallery: '두 폴더에서 비교할 이미지 파일을 찾지 못했습니다.',
    footerNote: 'ClearDiff에서 생성 · 독립형 시각적 회귀 갤러리 보고서',
  },
  de: {
    title: 'ClearDiff Visueller Regressions-Galeriebericht',
    leftDir: 'Linker Ordner',
    rightDir: 'Rechter Ordner',
    metricTotal: 'Bilder gesamt',
    metricDifferent: 'Unterschiedlich',
    metricIdentical: 'Identisch',
    metricOrphans: 'Einseitig',
    metricAvgSsim: 'Ø SSIM',
    metricErrors: 'Fehler',
    filterAll: 'Alle',
    filterDifferent: 'Unterschiedlich',
    filterIdentical: 'Identisch',
    filterOrphans: 'Einseitig',
    filterErrors: 'Fehler',
    statusIdentical: 'Identisch',
    statusDifferent: 'Unterschiedlich',
    statusLeftOnly: 'Nur links',
    statusRightOnly: 'Nur rechts',
    statusError: 'Fehler',
    colLeft: 'Links',
    colDiff: 'Diff-Überlagerung',
    colRight: 'Rechts',
    pillMismatch: 'Abweichung',
    truncatedNotice: 'Batch-Limit erreicht — Ergebnisse gekürzt',
    noPreview: 'Keine Vorschau',
    missingSide: 'Auf dieser Seite nicht vorhanden',
    zoomHint: 'Zum Vergrößern klicken',
    emptyGallery: 'Keine vergleichbaren Bilddateien gefunden.',
    footerNote: 'Erstellt mit ClearDiff · Eigenständiger visueller Regressionsbericht',
  },
  fr: {
    title: 'Rapport galerie de régression visuelle — ClearDiff',
    leftDir: 'Dossier gauche',
    rightDir: 'Dossier droit',
    metricTotal: 'Total images',
    metricDifferent: 'Différentes',
    metricIdentical: 'Identiques',
    metricOrphans: 'Orphelines',
    metricAvgSsim: 'SSIM moyen',
    metricErrors: 'Erreurs',
    filterAll: 'Toutes',
    filterDifferent: 'Différentes',
    filterIdentical: 'Identiques',
    filterOrphans: 'Orphelines',
    filterErrors: 'Erreurs',
    statusIdentical: 'Identique',
    statusDifferent: 'Différente',
    statusLeftOnly: 'Gauche seul',
    statusRightOnly: 'Droite seul',
    statusError: 'Erreur',
    colLeft: 'Gauche',
    colDiff: 'Superposition diff',
    colRight: 'Droite',
    pillMismatch: 'Écart',
    truncatedNotice: 'Limite atteinte — résultats tronqués',
    noPreview: 'Aucun aperçu',
    missingSide: 'Absent de ce côté',
    zoomHint: 'Cliquer pour zoomer',
    emptyGallery: 'Aucune image comparable trouvée dans les deux dossiers.',
    footerNote: 'Généré par ClearDiff · Rapport autonome de régression visuelle',
  },
  es: {
    title: 'Informe de galería de regresión visual — ClearDiff',
    leftDir: 'Carpeta izquierda',
    rightDir: 'Carpeta derecha',
    metricTotal: 'Total de imágenes',
    metricDifferent: 'Diferentes',
    metricIdentical: 'Idénticas',
    metricOrphans: 'Huérfanas',
    metricAvgSsim: 'SSIM medio',
    metricErrors: 'Errores',
    filterAll: 'Todas',
    filterDifferent: 'Diferentes',
    filterIdentical: 'Idénticas',
    filterOrphans: 'Huérfanas',
    filterErrors: 'Errores',
    statusIdentical: 'Idéntica',
    statusDifferent: 'Diferente',
    statusLeftOnly: 'Solo izquierda',
    statusRightOnly: 'Solo derecha',
    statusError: 'Error',
    colLeft: 'Izquierda',
    colDiff: 'Capa de diferencias',
    colRight: 'Derecha',
    pillMismatch: 'Diferencia',
    truncatedNotice: 'Límite alcanzado — resultados truncados',
    noPreview: 'Sin vista previa',
    missingSide: 'Ausente en este lado',
    zoomHint: 'Haz clic para ampliar',
    emptyGallery: 'No se encontraron imágenes comparables en ambas carpetas.',
    footerNote: 'Generado por ClearDiff · Informe autónomo de regresión visual',
  },
  pt: {
    title: 'Relatório de galeria de regressão visual — ClearDiff',
    leftDir: 'Pasta esquerda',
    rightDir: 'Pasta direita',
    metricTotal: 'Total de imagens',
    metricDifferent: 'Diferentes',
    metricIdentical: 'Idênticas',
    metricOrphans: 'Órfãs',
    metricAvgSsim: 'SSIM médio',
    metricErrors: 'Erros',
    filterAll: 'Todas',
    filterDifferent: 'Diferentes',
    filterIdentical: 'Idênticas',
    filterOrphans: 'Órfãs',
    filterErrors: 'Erros',
    statusIdentical: 'Idêntica',
    statusDifferent: 'Diferente',
    statusLeftOnly: 'Apenas esquerda',
    statusRightOnly: 'Apenas direita',
    statusError: 'Erro',
    colLeft: 'Esquerda',
    colDiff: 'Sobreposição de diff',
    colRight: 'Direita',
    pillMismatch: 'Divergência',
    truncatedNotice: 'Limite atingido — resultados truncados',
    noPreview: 'Sem prévia',
    missingSide: 'Ausente deste lado',
    zoomHint: 'Clique para ampliar',
    emptyGallery: 'Nenhuma imagem comparável encontrada nas duas pastas.',
    footerNote: 'Gerado pelo ClearDiff · Relatório independente de regressão visual',
  },
  ru: {
    title: 'Отчёт галереи визуальной регрессии — ClearDiff',
    leftDir: 'Левая папка',
    rightDir: 'Правая папка',
    metricTotal: 'Всего изображений',
    metricDifferent: 'Различаются',
    metricIdentical: 'Идентичны',
    metricOrphans: 'Только с одной стороны',
    metricAvgSsim: 'Сред. SSIM',
    metricErrors: 'Ошибки',
    filterAll: 'Все',
    filterDifferent: 'Различия',
    filterIdentical: 'Идентичны',
    filterOrphans: 'Односторонние',
    filterErrors: 'Ошибки',
    statusIdentical: 'Идентично',
    statusDifferent: 'Различается',
    statusLeftOnly: 'Только слева',
    statusRightOnly: 'Только справа',
    statusError: 'Ошибка',
    colLeft: 'Слева',
    colDiff: 'Слой различий',
    colRight: 'Справа',
    pillMismatch: 'Расхождение',
    truncatedNotice: 'Достигнут предел пакета — результаты обрезаны',
    noPreview: 'Нет предпросмотра',
    missingSide: 'Отсутствует с этой стороны',
    zoomHint: 'Нажмите для увеличения',
    emptyGallery: 'Изображения для сравнения не найдены.',
    footerNote: 'Создано в ClearDiff · Автономный отчёт визуальной регрессии',
  },
  ar: {
    title: 'تقرير معرض الانحدار البصري — ClearDiff',
    leftDir: 'المجلد الأيسر',
    rightDir: 'المجلد الأيمن',
    metricTotal: 'إجمالي الصور',
    metricDifferent: 'مختلفة',
    metricIdentical: 'متطابقة',
    metricOrphans: 'من جانب واحد',
    metricAvgSsim: 'متوسط SSIM',
    metricErrors: 'أخطاء',
    filterAll: 'الكل',
    filterDifferent: 'مختلفة',
    filterIdentical: 'متطابقة',
    filterOrphans: 'من جانب واحد',
    filterErrors: 'أخطاء',
    statusIdentical: 'متطابقة',
    statusDifferent: 'مختلفة',
    statusLeftOnly: 'الأيسر فقط',
    statusRightOnly: 'الأيمن فقط',
    statusError: 'خطأ',
    colLeft: 'الصورة اليسرى',
    colDiff: 'طبقة الفروقات',
    colRight: 'الصورة اليمنى',
    pillMismatch: 'الاختلاف',
    truncatedNotice: 'تم بلوغ الحد الأقصى — تم اختصار النتائج',
    noPreview: 'لا توجد معاينة',
    missingSide: 'غير موجود في هذا الجانب',
    zoomHint: 'انقر للتكبير',
    emptyGallery: 'لم يتم العثور على صور قابلة للمقارنة في المجلدين.',
    footerNote: 'تم الإنشاء بواسطة ClearDiff · تقرير مستقل للانحدار البصري',
  },
  hi: {
    title: 'ClearDiff विज़ुअल रिग्रेशन गैलरी रिपोर्ट',
    leftDir: 'बायाँ फ़ोल्डर',
    rightDir: 'दायाँ फ़ोल्डर',
    metricTotal: 'कुल छवियाँ',
    metricDifferent: 'अंतरयुक्त',
    metricIdentical: 'समान',
    metricOrphans: 'एकतरफ़ा',
    metricAvgSsim: 'औसत SSIM',
    metricErrors: 'त्रुटियाँ',
    filterAll: 'सभी',
    filterDifferent: 'अंतरयुक्त',
    filterIdentical: 'समान',
    filterOrphans: 'एकतरफ़ा',
    filterErrors: 'त्रुटियाँ',
    statusIdentical: 'समान',
    statusDifferent: 'अंतरयुक्त',
    statusLeftOnly: 'केवल बाएँ',
    statusRightOnly: 'केवल दाएँ',
    statusError: 'त्रुटि',
    colLeft: 'बायाँ',
    colDiff: 'अंतर ओवरले',
    colRight: 'दायाँ',
    pillMismatch: 'अंतर',
    truncatedNotice: 'बैच सीमा पूर्ण — परिणाम संक्षिप्त किए गए',
    noPreview: 'कोई पूर्वावलोकन नहीं',
    missingSide: 'इस ओर अनुपस्थित',
    zoomHint: 'ज़ूम करने के लिए क्लिक करें',
    emptyGallery: 'दोनों फ़ोल्डरों में कोई तुलना योग्य छवि नहीं मिली।',
    footerNote: 'ClearDiff द्वारा निर्मित · स्व-निहित विज़ुअल रिग्रेशन रिपोर्ट',
  },
  id: {
    title: 'Laporan Galeri Regresi Visual — ClearDiff',
    leftDir: 'Folder Kiri',
    rightDir: 'Folder Kanan',
    metricTotal: 'Total Gambar',
    metricDifferent: 'Berbeda',
    metricIdentical: 'Identik',
    metricOrphans: 'Satu Sisi',
    metricAvgSsim: 'Rata-rata SSIM',
    metricErrors: 'Galat',
    filterAll: 'Semua',
    filterDifferent: 'Berbeda',
    filterIdentical: 'Identik',
    filterOrphans: 'Satu Sisi',
    filterErrors: 'Galat',
    statusIdentical: 'Identik',
    statusDifferent: 'Berbeda',
    statusLeftOnly: 'Hanya Kiri',
    statusRightOnly: 'Hanya Kanan',
    statusError: 'Galat',
    colLeft: 'Gambar Kiri',
    colDiff: 'Hamparan Perbedaan',
    colRight: 'Gambar Kanan',
    pillMismatch: 'Selisih',
    truncatedNotice: 'Batas gambar tercapai — hasil dipotong',
    noPreview: 'Tanpa pratinjau',
    missingSide: 'Tidak ada di sisi ini',
    zoomHint: 'Klik untuk memperbesar',
    emptyGallery: 'Tidak ada file gambar yang ditemukan di kedua folder.',
    footerNote: 'Dibuat oleh ClearDiff · Laporan galeri regresi visual mandiri',
  },
  it: {
    title: 'Rapporto galleria di regressione visiva — ClearDiff',
    leftDir: 'Cartella sinistra',
    rightDir: 'Cartella destra',
    metricTotal: 'Totale immagini',
    metricDifferent: 'Differenti',
    metricIdentical: 'Identiche',
    metricOrphans: 'Orfane',
    metricAvgSsim: 'SSIM medio',
    metricErrors: 'Errori',
    filterAll: 'Tutte',
    filterDifferent: 'Differenti',
    filterIdentical: 'Identiche',
    filterOrphans: 'Orfane',
    filterErrors: 'Errori',
    statusIdentical: 'Identica',
    statusDifferent: 'Differente',
    statusLeftOnly: 'Solo sinistra',
    statusRightOnly: 'Solo destra',
    statusError: 'Errore',
    colLeft: 'Sinistra',
    colDiff: 'Differenze',
    colRight: 'Destra',
    pillMismatch: 'Scostamento',
    truncatedNotice: 'Limite massimo raggiunto — elenco troncato',
    noPreview: 'Nessuna anteprima',
    missingSide: 'Assente su questo lato',
    zoomHint: 'Clicca per ingrandire',
    emptyGallery: 'Nessuna immagine trovata nelle due cartelle.',
    footerNote: 'Generato da ClearDiff · Rapporto autonomo di regressione visiva',
  },
  tr: {
    title: 'ClearDiff Görsel Regresyon Galeri Raporu',
    leftDir: 'Sol Klasör',
    rightDir: 'Sağ Klasör',
    metricTotal: 'Toplam Görsel',
    metricDifferent: 'Farklı',
    metricIdentical: 'Aynı',
    metricOrphans: 'Tek Taraflı',
    metricAvgSsim: 'Ort. SSIM',
    metricErrors: 'Hatalar',
    filterAll: 'Tümü',
    filterDifferent: 'Farklı',
    filterIdentical: 'Aynı',
    filterOrphans: 'Tek Taraflı',
    filterErrors: 'Hatalar',
    statusIdentical: 'Aynı',
    statusDifferent: 'Farklı',
    statusLeftOnly: 'Yalnızca Sol',
    statusRightOnly: 'Yalnızca Sağ',
    statusError: 'Hata',
    colLeft: 'Sol Görsel',
    colDiff: 'Fark Katmanı',
    colRight: 'Sağ Görsel',
    pillMismatch: 'Fark',
    truncatedNotice: 'Görsel sınırına ulaşıldı — sonuçlar kırpıldı',
    noPreview: 'Önizleme yok',
    missingSide: 'Bu tarafta yok',
    zoomHint: 'Yakınlaştırmak için tıklayın',
    emptyGallery: 'İki klasörde karşılaştırılacak görsel bulunamadı.',
    footerNote: 'ClearDiff tarafından oluşturuldu · Bağımsız görsel regresyon raporu',
  },
  vi: {
    title: 'Báo cáo thư viện hồi quy hình ảnh — ClearDiff',
    leftDir: 'Thư mục trái',
    rightDir: 'Thư mục phải',
    metricTotal: 'Tổng số ảnh',
    metricDifferent: 'Có khác biệt',
    metricIdentical: 'Giống hệt',
    metricOrphans: 'Chỉ một bên',
    metricAvgSsim: 'SSIM trung bình',
    metricErrors: 'Lỗi',
    filterAll: 'Tất cả',
    filterDifferent: 'Khác biệt',
    filterIdentical: 'Giống hệt',
    filterOrphans: 'Một bên',
    filterErrors: 'Lỗi',
    statusIdentical: 'Giống hệt',
    statusDifferent: 'Khác biệt',
    statusLeftOnly: 'Chỉ bên trái',
    statusRightOnly: 'Chỉ bên phải',
    statusError: 'Lỗi',
    colLeft: 'Ảnh trái',
    colDiff: 'Lớp khác biệt',
    colRight: 'Ảnh phải',
    pillMismatch: 'Sai lệch',
    truncatedNotice: 'Đã đạt giới hạn số lượng — kết quả đã được rút gọn',
    noPreview: 'Không có xem trước',
    missingSide: 'Không có ở bên này',
    zoomHint: 'Nhấp để phóng to',
    emptyGallery: 'Không tìm thấy tệp hình ảnh nào trong hai thư mục.',
    footerNote: 'Được tạo bởi ClearDiff · Báo cáo thư viện hồi quy hình ảnh độc lập',
  },
  nl: {
    title: 'ClearDiff Visueel Regressie-galerijrapport',
    leftDir: 'Linkermap',
    rightDir: 'Rechtermap',
    metricTotal: 'Totaal afbeeldingen',
    metricDifferent: 'Verschillend',
    metricIdentical: 'Identiek',
    metricOrphans: 'Eenzijdig',
    metricAvgSsim: 'Gem. SSIM',
    metricErrors: 'Fouten',
    filterAll: 'Alle',
    filterDifferent: 'Verschillend',
    filterIdentical: 'Identiek',
    filterOrphans: 'Eenzijdig',
    filterErrors: 'Fouten',
    statusIdentical: 'Identiek',
    statusDifferent: 'Verschillend',
    statusLeftOnly: 'Alleen links',
    statusRightOnly: 'Alleen rechts',
    statusError: 'Fout',
    colLeft: 'Links',
    colDiff: 'Verschil',
    colRight: 'Rechts',
    pillMismatch: 'Afwijking',
    truncatedNotice: 'Maximum aantal bereikt — resultaten ingekort',
    noPreview: 'Geen voorbeeld',
    missingSide: 'Ontbreekt aan deze kant',
    zoomHint: 'Klik om in te zoomen',
    emptyGallery: 'Geen afbeeldingen gevonden in beide mappen.',
    footerNote: 'Gegenereerd door ClearDiff · Zelfstandig visueel regressierapport',
  },
  bn: {
    title: 'ClearDiff ভিজ্যুয়াল রিগ্রেশন গ্যালারি রিপোর্ট',
    leftDir: 'বাম ফোল্ডার',
    rightDir: 'ডান ফোল্ডার',
    metricTotal: 'মোট ছবি',
    metricDifferent: 'ভিন্ন',
    metricIdentical: 'অভিন্ন',
    metricOrphans: 'একপাক্ষিক',
    metricAvgSsim: 'গড় SSIM',
    metricErrors: 'ত্রুটি',
    filterAll: 'সব',
    filterDifferent: 'ভিন্ন',
    filterIdentical: 'অভিন্ন',
    filterOrphans: 'একপাক্ষিক',
    filterErrors: 'ত্রুটি',
    statusIdentical: 'অভিন্ন',
    statusDifferent: 'ভিন্ন',
    statusLeftOnly: 'শুধু বাম',
    statusRightOnly: 'শুধু ডান',
    statusError: 'ত্রুটি',
    colLeft: 'বাম',
    colDiff: 'পার্থক্য ওভারলে',
    colRight: 'ডান',
    pillMismatch: 'অমিল',
    truncatedNotice: 'সর্বোচ্চ সীমা পূর্ণ — ফলাফল সংক্ষিপ্ত করা হয়েছে',
    noPreview: 'প্রাকদর্শন নেই',
    missingSide: 'এই পাশে অনুপস্থিত',
    zoomHint: 'বড় করতে ক্লিক করুন',
    emptyGallery: 'উভয় ফোল্ডারে কোনো তুলনাযোগ্য ছবি পাওয়া যায়নি।',
    footerNote: 'ClearDiff দ্বারা নির্মিত · স্বয়ংসম্পূর্ণ ভিজ্যুয়াল রিগ্রেশন রিপোর্ট',
  },
};

function renderGalleryThumbSlotWeb(
  zoomId: string,
  slotLabel: string,
  url: string | null | undefined,
  altText: string,
  emptyLabel: string,
  zoomHint: string,
): string {
  const escSlot = escapeHtmlWeb(slotLabel);
  const escHint = escapeHtmlWeb(zoomHint);
  const escAlt = escapeHtmlWeb(altText);
  const safeSrc = sanitizeImageDataUrlWeb(url);
  const stage = safeSrc
    ? `<input type="checkbox" id="${zoomId}" class="zoom-toggle" /><label for="${zoomId}" class="thumb-stage" title="${escHint}"><img src="${escapeHtmlWeb(safeSrc)}" alt="${escAlt}" loading="lazy" /><span class="zoom-tip">${escHint}</span></label>`
    : `<div class="thumb-stage thumb-empty"><span>${escapeHtmlWeb(emptyLabel)}</span></div>`;
  return `<div class="thumb-slot"><div class="thumb-slot-lbl">${escSlot}</div>${stage}</div>`;
}

/**
 * Generates a self-contained, print-friendly, XSS-hardened Visual Regression Gallery HTML report
 * supporting all 18 locales (including RTL Arabic), pure-CSS status filtering, 3-up thumbnail
 * lightboxes, and strict `data:image/*;base64,` URL validation.
 */
export function exportImageGalleryHtmlWeb(
  report: ImageGalleryReportWeb,
  locale?: string,
): string {
  const resolved = resolveReportLocaleWeb(locale);
  const lbl = pickLocaleStrings(IMAGE_GALLERY_HTML_LABELS_WEB, resolved.code);
  const orphansCount = (report.leftOnlyCount ?? 0) + (report.rightOnlyCount ?? 0);

  const pct = (n: number): string =>
    report.totalItems <= 0 ? '0.0%' : `${((n / report.totalItems) * 100).toFixed(1)}%`;

  const avgSsimMain =
    typeof report.avgSsim === 'number' && Number.isFinite(report.avgSsim)
      ? `${(report.avgSsim * 100).toFixed(2)}%`
      : '—';
  const avgSsimSub =
    typeof report.avgSsim === 'number' && Number.isFinite(report.avgSsim)
      ? report.avgSsim.toFixed(4)
      : '—';

  const truncatedHtml = report.truncated
    ? `<div class="trunc-banner">${escapeHtmlWeb(lbl.truncatedNotice)}</div>`
    : '';
  const errorsMetricHtml =
    report.errorCount > 0
      ? `<div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricErrors)}</div><div class="metric-val err">${report.errorCount}</div><div class="metric-sub">${pct(report.errorCount)}</div></div>`
      : '';

  const cards: string[] = [];
  if (!report.items || report.items.length === 0) {
    cards.push(`<div class="empty-state">${escapeHtmlWeb(lbl.emptyGallery)}</div>`);
  } else {
    for (let idx = 0; idx < report.items.length; idx++) {
      const item = report.items[idx];
      let statusCls = 'status-identical';
      let badgeCls = 'badge-ok';
      let statusText = lbl.statusIdentical;
      if (item.status === 'different') {
        statusCls = 'status-different';
        badgeCls = 'badge-diff';
        statusText = lbl.statusDifferent;
      } else if (item.status === 'leftOnly') {
        statusCls = 'status-left-only';
        badgeCls = 'badge-orphan';
        statusText = lbl.statusLeftOnly;
      } else if (item.status === 'rightOnly') {
        statusCls = 'status-right-only';
        badgeCls = 'badge-orphan';
        statusText = lbl.statusRightOnly;
      } else if (item.status === 'error') {
        statusCls = 'status-error';
        badgeCls = 'badge-err';
        statusText = lbl.statusError;
      }

      const pills: string[] = [];
      if (item.status === 'different' || item.status === 'identical') {
        const mCls = item.status === 'different' ? 'pill pill-diff' : 'pill pill-ok';
        pills.push(
          `<span class="${mCls}">${escapeHtmlWeb(lbl.pillMismatch)}: ${Number(item.mismatchPercent || 0).toFixed(2)}%</span>`,
        );
        if (typeof item.ssim === 'number' && Number.isFinite(item.ssim)) {
          pills.push(
            `<span class="pill">${escapeHtmlWeb(lbl.pillSsim)}: ${item.ssim.toFixed(4)}</span>`,
          );
        }
        if (typeof item.psnrDb === 'number' && Number.isFinite(item.psnrDb)) {
          pills.push(
            `<span class="pill">${escapeHtmlWeb(lbl.pillPsnr)}: ${item.psnrDb.toFixed(2)} dB</span>`,
          );
        } else if (item.status === 'identical' || item.ssim === 1) {
          pills.push(`<span class="pill">${escapeHtmlWeb(lbl.pillPsnr)}: ∞ dB</span>`);
        }
        if (
          item.leftWidth != null &&
          item.leftHeight != null &&
          item.rightWidth != null &&
          item.rightHeight != null
        ) {
          if (item.leftWidth === item.rightWidth && item.leftHeight === item.rightHeight) {
            pills.push(`<span class="pill mono">${item.leftWidth} × ${item.leftHeight}</span>`);
          } else {
            pills.push(
              `<span class="pill pill-warn mono">${item.leftWidth} × ${item.leftHeight} → ${item.rightWidth} × ${item.rightHeight}</span>`,
            );
          }
        }
      } else if (item.status === 'leftOnly' && item.leftWidth != null && item.leftHeight != null) {
        pills.push(`<span class="pill mono">${item.leftWidth} × ${item.leftHeight}</span>`);
      } else if (
        item.status === 'rightOnly' &&
        item.rightWidth != null &&
        item.rightHeight != null
      ) {
        pills.push(`<span class="pill mono">${item.rightWidth} × ${item.rightHeight}</span>`);
      }

      const leftEmpty = item.status === 'rightOnly' ? lbl.missingSide : lbl.noPreview;
      const rightEmpty = item.status === 'leftOnly' ? lbl.missingSide : lbl.noPreview;
      const leftSlot = renderGalleryThumbSlotWeb(
        `cd-gz-${idx}-l`,
        lbl.colLeft,
        item.leftThumbUrl,
        `${lbl.colLeft} — ${item.relPath}`,
        leftEmpty,
        lbl.zoomHint,
      );
      const diffSlot = renderGalleryThumbSlotWeb(
        `cd-gz-${idx}-d`,
        lbl.colDiff,
        item.diffThumbUrl,
        `${lbl.colDiff} — ${item.relPath}`,
        lbl.noPreview,
        lbl.zoomHint,
      );
      const rightSlot = renderGalleryThumbSlotWeb(
        `cd-gz-${idx}-r`,
        lbl.colRight,
        item.rightThumbUrl,
        `${lbl.colRight} — ${item.relPath}`,
        rightEmpty,
        lbl.zoomHint,
      );
      const errBanner =
        item.error && item.error.trim()
          ? `<div class="err-banner mono">${escapeHtmlWeb(item.error)}</div>`
          : '';
      const escRel = escapeHtmlWeb(item.relPath);
      cards.push(
        `<article class="g-card ${statusCls}"><div class="g-card-head"><div class="g-card-title-row"><span class="status-badge ${badgeCls}">${escapeHtmlWeb(statusText)}</span><span class="g-rel mono" title="${escRel}">${escRel}</span></div><div class="g-pills">${pills.join('')}</div></div>${errBanner}<div class="thumb-grid">${leftSlot}${diffSlot}${rightSlot}</div></article>`,
      );
    }
  }

  return `<!DOCTYPE html>
<html lang="${resolved.htmlLang}" dir="${resolved.htmlDir}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>${escapeHtmlWeb(lbl.title)}</title>
<style>
  :root{--bg:#12161d;--surface:#1b2029;--surface-2:#232936;--border:#313847;--text:#e6eaf2;--muted:#98a2b3;--accent:#38bdf8;--ok-bg:rgba(16,185,129,.16);--ok-fg:#34d399;--diff-bg:rgba(244,63,94,.16);--diff-fg:#fb7185;--warn-bg:rgba(245,158,11,.16);--warn-fg:#fbbf24;--err-bg:rgba(239,68,68,.18);--err-fg:#f87171;--checker-a:#181c24;--checker-b:#242a35}
  @media (prefers-color-scheme:light){:root{--bg:#f4f7fb;--surface:#fff;--surface-2:#f0f3f8;--border:#d9e1ec;--text:#161e2b;--muted:#5a6679;--accent:#0284c7;--ok-bg:rgba(16,185,129,.12);--ok-fg:#059669;--diff-bg:rgba(225,29,72,.10);--diff-fg:#be123c;--warn-bg:rgba(217,119,6,.12);--warn-fg:#b45309;--err-bg:rgba(220,38,38,.11);--err-fg:#b91c1c;--checker-a:#eef2f6;--checker-b:#dde4ee}}
  *{box-sizing:border-box}
  body{margin:0;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;background:var(--bg);color:var(--text);line-height:1.5}
  .wrap{max-width:1460px;margin:0 auto;padding:20px 24px 36px}
  .mono{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;direction:ltr;unicode-bidi:isolate}
  .report-header{background:var(--surface);border:1px solid var(--border);border-radius:12px;padding:18px 22px;margin-bottom:16px}
  .report-header h1{margin:0 0 10px;font-size:19px;font-weight:700}
  .dir-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:8px 18px;font-size:12.5px;color:var(--muted)}
  .dir-row{display:flex;gap:8px;align-items:baseline;min-width:0}
  .dir-lbl{font-weight:600;color:var(--text);flex-shrink:0}
  .dir-val{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .trunc-banner{margin-top:10px;padding:8px 12px;border-radius:8px;background:var(--warn-bg);color:var(--warn-fg);font-size:12.5px;font-weight:600}
  .metrics-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(175px,1fr));gap:12px;margin-bottom:16px}
  .metric-card{background:var(--surface);border:1px solid var(--border);border-radius:10px;padding:13px 15px;break-inside:avoid}
  .metric-lbl{font-size:11.5px;color:var(--muted);font-weight:600;margin-bottom:4px}
  .metric-val{font-size:20px;font-weight:700;font-variant-numeric:tabular-nums}
  .metric-val.ok{color:var(--ok-fg)}.metric-val.diff{color:var(--diff-fg)}.metric-val.warn{color:var(--warn-fg)}.metric-val.err{color:var(--err-fg)}
  .metric-sub{font-size:11.5px;color:var(--muted);margin-top:2px}
  .flt-radio{position:absolute;opacity:0;pointer-events:none}
  .filter-bar{display:flex;flex-wrap:wrap;gap:8px;margin-bottom:16px}
  .flt-btn{display:inline-flex;align-items:center;gap:6px;padding:6px 13px;border-radius:999px;font-size:12.5px;font-weight:600;background:var(--surface);color:var(--muted);border:1px solid var(--border);cursor:pointer;user-select:none}
  .flt-cnt{font-size:11px;padding:1px 6px;border-radius:999px;background:var(--surface-2)}
  #cd-f-all:checked~.filter-bar label[for="cd-f-all"],#cd-f-diff:checked~.filter-bar label[for="cd-f-diff"],#cd-f-ident:checked~.filter-bar label[for="cd-f-ident"],#cd-f-orphan:checked~.filter-bar label[for="cd-f-orphan"],#cd-f-err:checked~.filter-bar label[for="cd-f-err"]{background:rgba(56,189,248,.16);color:var(--accent);border-color:var(--accent)}
  #cd-f-diff:checked~.gallery-list .g-card:not(.status-different){display:none}
  #cd-f-ident:checked~.gallery-list .g-card:not(.status-identical){display:none}
  #cd-f-orphan:checked~.gallery-list .g-card:not(.status-left-only):not(.status-right-only){display:none}
  #cd-f-err:checked~.gallery-list .g-card:not(.status-error){display:none}
  .gallery-list{display:flex;flex-direction:column;gap:14px}
  .g-card{background:var(--surface);border:1px solid var(--border);border-radius:12px;overflow:hidden;break-inside:avoid}
  .g-card.status-different{border-inline-start:3px solid var(--diff-fg)}
  .g-card.status-identical{border-inline-start:3px solid var(--ok-fg)}
  .g-card.status-left-only,.g-card.status-right-only{border-inline-start:3px solid var(--warn-fg)}
  .g-card.status-error{border-inline-start:3px solid var(--err-fg)}
  .g-card-head{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:11px 14px;border-bottom:1px solid var(--border);background:var(--surface-2)}
  .g-card-title-row{display:flex;align-items:center;gap:10px;min-width:0}
  .g-rel{font-size:13px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .status-badge{display:inline-flex;align-items:center;padding:2px 10px;border-radius:999px;font-size:11.5px;font-weight:700;flex-shrink:0}
  .badge-ok{background:var(--ok-bg);color:var(--ok-fg)}.badge-diff{background:var(--diff-bg);color:var(--diff-fg)}.badge-orphan{background:var(--warn-bg);color:var(--warn-fg)}.badge-err{background:var(--err-bg);color:var(--err-fg)}
  .g-pills{display:flex;flex-wrap:wrap;gap:6px}
  .pill{font-size:11px;font-weight:600;color:var(--muted);background:var(--surface);border:1px solid var(--border);border-radius:6px;padding:2px 8px}
  .pill-diff{background:var(--diff-bg);color:var(--diff-fg);border-color:transparent}.pill-ok{background:var(--ok-bg);color:var(--ok-fg);border-color:transparent}.pill-warn{background:var(--warn-bg);color:var(--warn-fg);border-color:transparent}
  .err-banner{padding:8px 14px;font-size:12px;color:var(--err-fg);background:var(--err-bg);border-bottom:1px solid var(--border);word-break:break-word}
  .thumb-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px;padding:12px 14px}
  @media (max-width:760px){.thumb-grid{grid-template-columns:1fr}}
  .thumb-slot{display:flex;flex-direction:column;gap:6px}
  .thumb-slot-lbl{font-size:11.5px;font-weight:600;color:var(--muted)}
  .zoom-toggle{position:absolute;opacity:0;pointer-events:none}
  .thumb-stage{position:relative;display:flex;align-items:center;justify-content:center;min-height:150px;padding:8px;border:1px solid var(--border);border-radius:8px;background:repeating-conic-gradient(var(--checker-a) 0% 25%,var(--checker-b) 0% 50%) 50%/14px 14px;cursor:zoom-in}
  .thumb-stage img{max-width:100%;max-height:240px;object-fit:contain;border-radius:4px}
  .thumb-empty{cursor:default;color:var(--muted);font-size:12px}
  .zoom-tip{position:absolute;inset-inline-end:6px;bottom:6px;font-size:10px;padding:2px 6px;border-radius:4px;background:rgba(15,23,42,.72);color:#e2e8f0;opacity:0;pointer-events:none}
  .thumb-stage:hover .zoom-tip{opacity:1}
  .zoom-toggle:checked+.thumb-stage{position:fixed;inset:0;z-index:999;background:rgba(10,14,22,.88);border:none;border-radius:0;cursor:zoom-out;padding:24px}
  .zoom-toggle:checked+.thumb-stage img{max-width:92vw;max-height:88vh}
  .empty-state{padding:36px 20px;text-align:center;color:var(--muted);background:var(--surface);border:1px solid var(--border);border-radius:12px}
  footer{margin-top:20px;text-align:center;font-size:12px;color:var(--muted)}
  @media print{body{background:#fff;color:#000}.filter-bar,.zoom-tip{display:none!important}.g-card{border-color:#cbd5e1}}
</style>
</head>
<body>
<div class="wrap">
  <header class="report-header">
    <h1>${escapeHtmlWeb(lbl.title)}</h1>
    <div class="dir-grid">
      <div class="dir-row"><span class="dir-lbl">${escapeHtmlWeb(lbl.leftDir)}:</span><span class="dir-val mono">${escapeHtmlWeb(report.leftDir)}</span></div>
      <div class="dir-row"><span class="dir-lbl">${escapeHtmlWeb(lbl.rightDir)}:</span><span class="dir-val mono">${escapeHtmlWeb(report.rightDir)}</span></div>
    </div>
    ${truncatedHtml}
  </header>
  <section class="metrics-grid">
    <div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricTotal)}</div><div class="metric-val">${report.totalItems}</div><div class="metric-sub">100.0%</div></div>
    <div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricDifferent)}</div><div class="metric-val diff">${report.differentCount}</div><div class="metric-sub">${pct(report.differentCount)}</div></div>
    <div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricIdentical)}</div><div class="metric-val ok">${report.identicalCount}</div><div class="metric-sub">${pct(report.identicalCount)}</div></div>
    <div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricOrphans)}</div><div class="metric-val warn">${orphansCount}</div><div class="metric-sub">${pct(orphansCount)}</div></div>
    <div class="metric-card"><div class="metric-lbl">${escapeHtmlWeb(lbl.metricAvgSsim)}</div><div class="metric-val">${avgSsimMain}</div><div class="metric-sub">${avgSsimSub}</div></div>
    ${errorsMetricHtml}
  </section>
  <input type="radio" name="cd-flt" id="cd-f-all" class="flt-radio" checked />
  <input type="radio" name="cd-flt" id="cd-f-diff" class="flt-radio" />
  <input type="radio" name="cd-flt" id="cd-f-ident" class="flt-radio" />
  <input type="radio" name="cd-flt" id="cd-f-orphan" class="flt-radio" />
  <input type="radio" name="cd-flt" id="cd-f-err" class="flt-radio" />
  <nav class="filter-bar">
    <label for="cd-f-all" class="flt-btn">${escapeHtmlWeb(lbl.filterAll)} <span class="flt-cnt">${report.totalItems}</span></label>
    <label for="cd-f-diff" class="flt-btn">${escapeHtmlWeb(lbl.filterDifferent)} <span class="flt-cnt">${report.differentCount}</span></label>
    <label for="cd-f-ident" class="flt-btn">${escapeHtmlWeb(lbl.filterIdentical)} <span class="flt-cnt">${report.identicalCount}</span></label>
    <label for="cd-f-orphan" class="flt-btn">${escapeHtmlWeb(lbl.filterOrphans)} <span class="flt-cnt">${orphansCount}</span></label>
    ${report.errorCount > 0 ? `<label for="cd-f-err" class="flt-btn">${escapeHtmlWeb(lbl.filterErrors)} <span class="flt-cnt">${report.errorCount}</span></label>` : ''}
  </nav>
  <main class="gallery-list">
    ${cards.join('\n    ')}
  </main>
  <footer>${escapeHtmlWeb(lbl.footerNote)}</footer>
</div>
</body>
</html>`;
}



