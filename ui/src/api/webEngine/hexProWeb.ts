/**
 * Pure-TypeScript Hex Pro & Audio Waveform Engine for Web / HarmonyOS PC parity:
 * - 3-Way Hex Compare & Byte-Level Auto-Merge (`compareHexThreeWayWeb`, `mergeHexThreeWayBytesWeb`)
 * - Authentic IPS & BPS1 Binary Patch Export & Apply with strict 3x CRC32 verification
 * - Declarative Custom JSON Struct Template Parser (`parseBinaryCustomTemplateWeb`)
 * - Multi-Architecture Disassembler (`x86_64`, `wasm`, `arm64`)
 * - Pure-TS WAV (PCM 8/16/24/32, IEEE f32/f64, WAVE_FORMAT_EXTENSIBLE) & AIFF Audio Waveform Compare
 */

import type { BinaryFieldNode, BinaryStructureReport, HexBytePatch } from '../types';
import { computeCrc32Web } from './archiveXlsx';
import { StreamingSha256 } from './encodingBinary';

const MAX_HEX_EDIT_BYTES = 128 * 1024 * 1024;
const MAX_HEX_PAGE_BYTES = 65_536;

function sha256HexSync(bytes: Uint8Array): string {
  const hasher = new StreamingSha256();
  hasher.update(bytes);
  return hasher.digestHex();
}

function crc32HexSync(bytes: Uint8Array): string {
  return (computeCrc32Web(bytes) >>> 0).toString(16).padStart(8, '0');
}

function formatHexPreview(bytes: Uint8Array, maxBytes = 32): string {
  const shown = Math.min(bytes.length, maxBytes);
  const parts: string[] = [];
  for (let i = 0; i < shown; i++) {
    parts.push(bytes[i].toString(16).toUpperCase().padStart(2, '0'));
  }
  const joined = parts.join(' ');
  return bytes.length > maxBytes ? `${joined} ...` : joined;
}

// ============================================================================
// 1. 3-Way Hex Compare & Byte-Level Merge
// ============================================================================

export type HexThreeWayByteStatusWeb =
  | 'equal'
  | 'autoLeft'
  | 'autoRight'
  | 'autoBothSame'
  | 'conflict';

export type HexThreeWayConflictPolicyWeb = 'left' | 'right' | 'base';

export interface HexThreeWayPageWeb {
  offset: number;
  pageSize: number;
  baseSize: number;
  leftSize: number;
  rightSize: number;
  baseBytes: number[];
  leftBytes: number[];
  rightBytes: number[];
  mergedBytes: number[];
  statuses: HexThreeWayByteStatusWeb[];
  conflictOffsets: number[];
}

export interface HexThreeWayMergeBytesResultWeb {
  mergedBytes: Uint8Array;
  outputSize: number;
  equalBytes: number;
  autoLeftBytes: number;
  autoRightBytes: number;
  conflictBytes: number;
  sha256: string;
}

function classifyThreeWayByte(
  b: number | undefined,
  l: number | undefined,
  r: number | undefined,
  policy: HexThreeWayConflictPolicyWeb,
): [HexThreeWayByteStatusWeb, number | undefined] {
  if (l === r) {
    return l === b ? ['equal', l] : ['autoBothSame', l];
  }
  if (r === b) {
    return ['autoLeft', l];
  }
  if (l === b) {
    return ['autoRight', r];
  }
  const picked = policy === 'left' ? l : policy === 'right' ? r : b;
  return ['conflict', picked];
}

function finalizeMergedOptBytes(mergedOpt: Array<number | undefined>): number[] {
  let end = mergedOpt.length;
  while (end > 0 && mergedOpt[end - 1] === undefined) {
    end--;
  }
  const out = new Array<number>(end);
  for (let i = 0; i < end; i++) {
    out[i] = mergedOpt[i] ?? 0;
  }
  return out;
}

/**
 * Compares aligned page slices from `baseBytes`, `leftBytes`, and `rightBytes` at `offset`,
 * returning per-byte statuses, absolute conflict offsets, and merged preview bytes.
 */
export function compareHexThreeWayWeb(
  baseBytes: Uint8Array,
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  offset = 0,
  pageSize = 4096,
): HexThreeWayPageWeb {
  const safeOffset = Math.max(0, Math.floor(Number(offset) || 0));
  const clampedSize = Math.max(16, Math.min(MAX_HEX_PAGE_BYTES, Math.floor(Number(pageSize) || 4096)));

  const sliceAt = (buf: Uint8Array): number[] => {
    if (safeOffset >= buf.length) return [];
    const sub = buf.subarray(safeOffset, Math.min(buf.length, safeOffset + clampedSize));
    return Array.from(sub);
  };

  const bSlice = sliceAt(baseBytes);
  const lSlice = sliceAt(leftBytes);
  const rSlice = sliceAt(rightBytes);
  const pageLen = Math.max(bSlice.length, lSlice.length, rSlice.length);

  const statuses: HexThreeWayByteStatusWeb[] = new Array(pageLen);
  const conflictOffsets: number[] = [];
  const mergedOpt: Array<number | undefined> = new Array(pageLen);

  for (let i = 0; i < pageLen; i++) {
    const b = i < bSlice.length ? bSlice[i] : undefined;
    const l = i < lSlice.length ? lSlice[i] : undefined;
    const r = i < rSlice.length ? rSlice[i] : undefined;
    const [status, picked] = classifyThreeWayByte(b, l, r, 'left');
    statuses[i] = status;
    mergedOpt[i] = picked;
    if (status === 'conflict') {
      conflictOffsets.push(safeOffset + i);
    }
  }

  return {
    offset: safeOffset,
    pageSize: clampedSize,
    baseSize: baseBytes.length,
    leftSize: leftBytes.length,
    rightSize: rightBytes.length,
    baseBytes: bSlice,
    leftBytes: lSlice,
    rightBytes: rSlice,
    mergedBytes: finalizeMergedOptBytes(mergedOpt),
    statuses,
    conflictOffsets,
  };
}

/**
 * Performs a full byte-level 3-way merge of `baseBytes`, `leftBytes`, and `rightBytes`
 * using `conflictPolicy` (`'left' | 'right' | 'base'`) and optional manual `overrides`.
 */
export function mergeHexThreeWayBytesWeb(
  baseBytes: Uint8Array,
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  conflictPolicy: HexThreeWayConflictPolicyWeb | string = 'left',
  overrides?: HexBytePatch[],
): HexThreeWayMergeBytesResultWeb {
  const normPolicy = String(conflictPolicy ?? 'left').trim().toLowerCase();
  if (normPolicy !== 'left' && normPolicy !== 'right' && normPolicy !== 'base') {
    throw new Error(
      `无效的冲突策略 '${conflictPolicy}'，仅支持 left / right / base / Invalid conflict policy '${conflictPolicy}'`,
    );
  }
  const policy: HexThreeWayConflictPolicyWeb = normPolicy;

  const overrideMap = new Map<number, number>();
  if (overrides && overrides.length > 0) {
    for (const patch of overrides) {
      const off = Math.floor(Number(patch.offset));
      if (!Number.isFinite(off) || off < 0 || off >= MAX_HEX_EDIT_BYTES) {
        throw new Error(
          `手动覆盖偏移 0x${Math.max(0, off).toString(16).toUpperCase()} 超出 128 MB 上限 / Manual override offset exceeds 128 MB limit`,
        );
      }
      overrideMap.set(off, patch.value & 0xff);
    }
  }

  const maxLen = Math.max(baseBytes.length, leftBytes.length, rightBytes.length);
  if (maxLen > MAX_HEX_EDIT_BYTES) {
    throw new Error('输入文件超过三向二进制合并 128 MB 上限 / Input exceeds 128 MB 3-way hex merge limit');
  }

  let equalBytes = 0;
  let autoLeftBytes = 0;
  let autoRightBytes = 0;
  let conflictBytes = 0;

  const mergedOpt: Array<number | undefined> = new Array(maxLen);
  for (let i = 0; i < maxLen; i++) {
    const b = i < baseBytes.length ? baseBytes[i] : undefined;
    const l = i < leftBytes.length ? leftBytes[i] : undefined;
    const r = i < rightBytes.length ? rightBytes[i] : undefined;
    const [status, picked] = classifyThreeWayByte(b, l, r, policy);
    if (status === 'equal' || status === 'autoBothSame') equalBytes++;
    else if (status === 'autoLeft') autoLeftBytes++;
    else if (status === 'autoRight') autoRightBytes++;
    else conflictBytes++;
    mergedOpt[i] = picked;
  }

  for (const [off, val] of overrideMap.entries()) {
    while (mergedOpt.length <= off) mergedOpt.push(undefined);
    mergedOpt[off] = val;
  }

  const finalized = finalizeMergedOptBytes(mergedOpt);
  if (finalized.length > MAX_HEX_EDIT_BYTES) {
    throw new Error('合并输出超过 128 MB 上限 / Merged output exceeds 128 MB limit');
  }
  const mergedBytes = new Uint8Array(finalized);
  const sha256 = sha256HexSync(mergedBytes);

  return {
    mergedBytes,
    outputSize: mergedBytes.length,
    equalBytes,
    autoLeftBytes,
    autoRightBytes,
    conflictBytes,
    sha256,
  };
}

// ============================================================================
// 2. Authentic IPS & BPS1 Binary Patch Export & Apply (with 3x CRC32 check)
// ============================================================================

export type BinaryPatchFormatWeb = 'ips' | 'bps';

export interface BinaryPatchExportResultWeb {
  format: BinaryPatchFormatWeb;
  patchBytes: Uint8Array;
  sourceSize: number;
  targetSize: number;
  patchSize: number;
  hunkCount: number;
  sourceCrc32: string;
  targetCrc32: string;
  patchCrc32: string;
  patchSha256: string;
}

export interface BinaryPatchApplyResultWeb {
  format: BinaryPatchFormatWeb;
  outputBytes: Uint8Array;
  sourceSize: number;
  outputSize: number;
  appliedHunks: number;
  crcVerified: boolean;
  outputCrc32: string;
  outputSha256: string;
}

const IPS_EOF_OFFSET = 0x454f46;
const IPS_MAX_OFFSET = 0xffffff;
const IPS_MAX_FILE_BYTES = 16 * 1024 * 1024;
const IPS_RLE_MIN_RUN = 8;
const BPS_FOOTER_LEN = 12;
const BPS_MIN_COPY_LEN = 5;

function pushU24BE(out: number[], val: number): void {
  out.push((val >>> 16) & 0xff, (val >>> 8) & 0xff, val & 0xff);
}

function pushU16BE(out: number[], val: number): void {
  out.push((val >>> 8) & 0xff, val & 0xff);
}

function readU24BE(data: Uint8Array, pos: number): number | null {
  if (pos + 3 > data.length) return null;
  return ((data[pos] << 16) | (data[pos + 1] << 8) | data[pos + 2]) >>> 0;
}

function readU16BE(data: Uint8Array, pos: number): number | null {
  if (pos + 2 > data.length) return null;
  return ((data[pos] << 8) | data[pos + 1]) >>> 0;
}

function readU32LE(data: Uint8Array, pos: number): number | null {
  if (pos + 4 > data.length) return null;
  return (
    (data[pos] | (data[pos + 1] << 8) | (data[pos + 2] << 16) | (data[pos + 3] << 24)) >>> 0
  );
}

function pushU32LE(out: number[], val: number): void {
  out.push(val & 0xff, (val >>> 8) & 0xff, (val >>> 16) & 0xff, (val >>> 24) & 0xff);
}

function emitIpsNormalRecord(
  patch: number[],
  target: Uint8Array,
  startArg: number,
  end: number,
  counter: { hunks: number },
): void {
  let start = startArg;
  while (start < end) {
    if (start === IPS_EOF_OFFSET) start -= 1;
    if (start > IPS_MAX_OFFSET) {
      throw new Error('IPS 补丁偏移超出 24 位上限 (16 MiB) / IPS offset exceeds 24-bit limit');
    }
    const chunkLen = Math.min(end - start, 0xffff);
    pushU24BE(patch, start);
    pushU16BE(patch, chunkLen);
    for (let k = 0; k < chunkLen; k++) patch.push(target[start + k]);
    counter.hunks++;
    start += chunkLen;
  }
}

function emitIpsRleRecord(
  patch: number[],
  target: Uint8Array,
  startArg: number,
  countArg: number,
  byteVal: number,
  counter: { hunks: number },
): void {
  let start = startArg;
  let count = countArg;
  if (start === IPS_EOF_OFFSET) {
    const prefixEnd = Math.min(start + 1, target.length);
    emitIpsNormalRecord(patch, target, start - 1, prefixEnd, counter);
    start = prefixEnd;
    count = Math.max(0, count - 1);
  }
  while (count > 0) {
    if (start > IPS_MAX_OFFSET) {
      throw new Error('IPS 补丁偏移超出 24 位上限 (16 MiB) / IPS offset exceeds 24-bit limit');
    }
    if (start === IPS_EOF_OFFSET) {
      const prefixEnd = Math.min(start + 1, target.length);
      emitIpsNormalRecord(patch, target, start - 1, prefixEnd, counter);
      start = prefixEnd;
      count = Math.max(0, count - 1);
      continue;
    }
    const run = Math.min(count, 0xffff);
    pushU24BE(patch, start);
    pushU16BE(patch, 0); // RLE sentinel
    pushU16BE(patch, run);
    patch.push(byteVal);
    counter.hunks++;
    start += run;
    count -= run;
  }
}

function encodeIpsBytes(source: Uint8Array, target: Uint8Array): { patchBytes: Uint8Array; hunkCount: number } {
  if (source.length > IPS_MAX_FILE_BYTES || target.length > IPS_MAX_FILE_BYTES) {
    throw new Error(
      'IPS 补丁仅支持不超过 16 MiB 的文件，大文件请使用 BPS 格式 / IPS supports files up to 16 MiB',
    );
  }
  if (target.length < source.length && target.length > IPS_MAX_OFFSET) {
    throw new Error('IPS 截断长度超出 24 位上限 / IPS truncation size exceeds 24-bit limit');
  }

  const patch: number[] = [0x50, 0x41, 0x54, 0x43, 0x48]; // "PATCH"
  const counter = { hunks: 0 };

  const spans: Array<[number, number]> = [];
  let i = 0;
  while (i < target.length) {
    if (i < source.length && target[i] === source[i]) {
      i++;
      continue;
    }
    const start = i;
    while (i < target.length && (i >= source.length || target[i] !== source[i])) {
      i++;
    }
    const end = i;
    if (spans.length > 0 && start - spans[spans.length - 1][1] <= 5) {
      spans[spans.length - 1][1] = end;
    } else {
      spans.push([start, end]);
    }
  }

  for (const [spanStart, spanEnd] of spans) {
    let cursor = spanStart;
    let litStart = spanStart;
    while (cursor < spanEnd) {
      const b = target[cursor];
      let runEnd = cursor + 1;
      while (runEnd < spanEnd && target[runEnd] === b) runEnd++;
      const runLen = runEnd - cursor;
      if (runLen >= IPS_RLE_MIN_RUN) {
        if (litStart < cursor) {
          emitIpsNormalRecord(patch, target, litStart, cursor, counter);
        }
        emitIpsRleRecord(patch, target, cursor, runLen, b, counter);
        cursor = runEnd;
        litStart = runEnd;
      } else {
        cursor = runEnd;
      }
    }
    if (litStart < spanEnd) {
      emitIpsNormalRecord(patch, target, litStart, spanEnd, counter);
    }
  }

  patch.push(0x45, 0x4f, 0x46); // "EOF"
  if (target.length < source.length) {
    pushU24BE(patch, target.length);
  }
  return { patchBytes: new Uint8Array(patch), hunkCount: counter.hunks };
}

function decodeIpsBytes(source: Uint8Array, patch: Uint8Array): { outputBytes: Uint8Array; appliedHunks: number } {
  if (
    patch.length < 8 ||
    patch[0] !== 0x50 ||
    patch[1] !== 0x41 ||
    patch[2] !== 0x54 ||
    patch[3] !== 0x43 ||
    patch[4] !== 0x48
  ) {
    throw new Error('无效的 IPS 补丁头（缺少 PATCH 魔数）/ Invalid IPS header');
  }

  let out = new Uint8Array(source);
  const ensureCapacity = (needed: number) => {
    if (needed > MAX_HEX_EDIT_BYTES) {
      throw new Error('IPS 输出大小超过限制 / IPS output exceeds 128 MB limit');
    }
    if (needed > out.length) {
      const grown = new Uint8Array(needed);
      grown.set(out, 0);
      out = grown;
    }
  };

  let pos = 5;
  let appliedHunks = 0;

  while (pos + 3 <= patch.length) {
    if (patch[pos] === 0x45 && patch[pos + 1] === 0x4f && patch[pos + 2] === 0x46) {
      pos += 3;
      if (pos === patch.length) {
        return { outputBytes: out, appliedHunks };
      }
      if (pos + 3 === patch.length) {
        const truncSize = readU24BE(patch, pos) ?? 0;
        if (truncSize > MAX_HEX_EDIT_BYTES) {
          throw new Error('IPS 截断目标大小超过限制 / IPS truncated target exceeds size limit');
        }
        const resized = new Uint8Array(truncSize);
        resized.set(out.subarray(0, Math.min(out.length, truncSize)), 0);
        return { outputBytes: resized, appliedHunks };
      }
      throw new Error('IPS 补丁 EOF 标记后存在无效尾部数据 / Trailing bytes after IPS EOF');
    }

    const offset = readU24BE(patch, pos);
    if (offset === null) throw new Error('IPS 记录偏移截断 / Truncated IPS record offset');
    pos += 3;

    const size = readU16BE(patch, pos);
    if (size === null) throw new Error('IPS 记录长度截断 / Truncated IPS record size');
    pos += 2;

    if (size === 0) {
      const rleLen = readU16BE(patch, pos);
      if (rleLen === null || pos + 2 >= patch.length) {
        throw new Error('IPS RLE 记录截断 / Truncated IPS RLE record');
      }
      pos += 2;
      const val = patch[pos++];
      if (rleLen === 0) {
        throw new Error('IPS RLE 记录长度不能为 0 / IPS RLE length cannot be zero');
      }
      const end = offset + rleLen;
      ensureCapacity(end);
      out.fill(val, offset, end);
    } else {
      if (pos + size > patch.length) {
        throw new Error('IPS 记录数据截断 / Truncated IPS record payload');
      }
      const end = offset + size;
      ensureCapacity(end);
      out.set(patch.subarray(pos, pos + size), offset);
      pos += size;
    }
    appliedHunks++;
  }

  throw new Error('IPS 补丁缺少 EOF 结束标记 / Missing IPS EOF footer');
}

// --- BPS (`BPS1`) Bijective VLQ Encoder / Decoder (BigInt-safe) ---

function bpsWriteNumber(out: number[], value: bigint): void {
  let data = value;
  while (true) {
    const x = Number(data & 0x7fn);
    data >>= 7n;
    if (data === 0n) {
      out.push(0x80 | x);
      break;
    }
    out.push(x);
    data -= 1n;
  }
}

function bpsReadNumber(data: Uint8Array, state: { pos: number }, limit: number): bigint {
  let result = 0n;
  let shift = 1n;
  for (let i = 0; i < 10; i++) {
    if (state.pos >= limit) {
      throw new Error('BPS 变长整数截断 / Truncated BPS variable-length integer');
    }
    const b = data[state.pos++];
    result += BigInt(b & 0x7f) * shift;
    if ((b & 0x80) !== 0) {
      return result;
    }
    shift <<= 7n;
    result += shift;
  }
  throw new Error('BPS 变长整数超出范围 / BPS variable-length integer too long');
}

function bpsEncodeSigned(delta: number): bigint {
  const d = BigInt(delta);
  return d < 0n ? ((-d) << 1n) | 1n : d << 1n;
}

function bpsDecodeSigned(raw: bigint): number {
  const mag = raw >> 1n;
  const val = (raw & 1n) !== 0n ? -mag : mag;
  const num = Number(val);
  if (!Number.isSafeInteger(num)) {
    throw new Error('BPS 有符号偏移溢出 / BPS signed delta overflow');
  }
  return num;
}

function hashFourBytes(buf: Uint8Array, off: number): number {
  const v =
    (buf[off] | (buf[off + 1] << 8) | (buf[off + 2] << 16) | (buf[off + 3] << 24)) >>> 0;
  return (Math.imul(v, 2_654_435_761) >>> 14) >>> 0;
}

function matchLenBytes(a: Uint8Array, aOff: number, b: Uint8Array, bOff: number): number {
  const maxLen = Math.min(a.length - aOff, b.length - bOff);
  let k = 0;
  while (k < maxLen && a[aOff + k] === b[bOff + k]) k++;
  return k;
}

function encodeBpsBytes(source: Uint8Array, target: Uint8Array): { patchBytes: Uint8Array; hunkCount: number } {
  const patch: number[] = [0x42, 0x50, 0x53, 0x31]; // "BPS1"
  bpsWriteNumber(patch, BigInt(source.length));
  bpsWriteNumber(patch, BigInt(target.length));
  bpsWriteNumber(patch, 0n); // metadata size = 0

  const TABLE_SIZE = 1 << 18;
  const TABLE_MASK = TABLE_SIZE - 1;
  let index: Int32Array | null = null;
  if (source.length >= 4) {
    index = new Int32Array(TABLE_SIZE).fill(-1);
    const stride = source.length > 8 * 1024 * 1024 ? 4 : 1;
    const limit = source.length - 3;
    for (let pos = 0; pos < limit; pos += stride) {
      index[hashFourBytes(source, pos) & TABLE_MASK] = pos;
    }
  }

  let outPos = 0;
  let sourceRel = 0;
  const literalBuf: number[] = [];
  let hunkCount = 0;

  const flushLiterals = () => {
    if (literalBuf.length === 0) return;
    bpsWriteNumber(patch, (BigInt(literalBuf.length - 1) << 2n) | 1n); // Action 1: TargetRead
    for (let k = 0; k < literalBuf.length; k++) patch.push(literalBuf[k]);
    literalBuf.length = 0;
    hunkCount++;
  };

  while (outPos < target.length) {
    const sameRun =
      outPos < source.length && source[outPos] === target[outPos]
        ? matchLenBytes(source, outPos, target, outPos)
        : 0;
    if (sameRun >= 4 || (sameRun >= 1 && literalBuf.length === 0)) {
      flushLiterals();
      bpsWriteNumber(patch, BigInt(sameRun - 1) << 2n); // Action 0: SourceRead
      outPos += sameRun;
      continue;
    }

    if (index && outPos + BPS_MIN_COPY_LEN <= target.length) {
      let bestSrc = -1;
      let bestLen = 0;

      if (sourceRel >= 0 && sourceRel < source.length && source[sourceRel] === target[outPos]) {
        const m = matchLenBytes(source, sourceRel, target, outPos);
        if (m > bestLen) {
          bestLen = m;
          bestSrc = sourceRel;
        }
      }

      const cand = index[hashFourBytes(target, outPos) & TABLE_MASK];
      if (cand >= 0 && cand < source.length && source[cand] === target[outPos]) {
        const m = matchLenBytes(source, cand, target, outPos);
        if (m > bestLen) {
          bestLen = m;
          bestSrc = cand;
        }
      }

      if (bestSrc >= 0 && bestLen >= BPS_MIN_COPY_LEN && bestLen > sameRun) {
        flushLiterals();
        bpsWriteNumber(patch, (BigInt(bestLen - 1) << 2n) | 2n); // Action 2: SourceCopy
        const delta = bestSrc - sourceRel;
        bpsWriteNumber(patch, bpsEncodeSigned(delta));
        sourceRel = bestSrc + bestLen;
        outPos += bestLen;
        hunkCount++;
        continue;
      }
    }

    literalBuf.push(target[outPos++]);
  }

  flushLiterals();

  const sourceCrc = computeCrc32Web(source) >>> 0;
  const targetCrc = computeCrc32Web(target) >>> 0;
  pushU32LE(patch, sourceCrc);
  pushU32LE(patch, targetCrc);
  const prePatch = new Uint8Array(patch);
  const patchCrc = computeCrc32Web(prePatch) >>> 0;
  const finalPatch = new Uint8Array(prePatch.length + 4);
  finalPatch.set(prePatch, 0);
  finalPatch[prePatch.length] = patchCrc & 0xff;
  finalPatch[prePatch.length + 1] = (patchCrc >>> 8) & 0xff;
  finalPatch[prePatch.length + 2] = (patchCrc >>> 16) & 0xff;
  finalPatch[prePatch.length + 3] = (patchCrc >>> 24) & 0xff;

  return { patchBytes: finalPatch, hunkCount };
}

function decodeBpsBytes(source: Uint8Array, patch: Uint8Array): { outputBytes: Uint8Array; appliedHunks: number } {
  if (
    patch.length < 4 + BPS_FOOTER_LEN ||
    patch[0] !== 0x42 ||
    patch[1] !== 0x50 ||
    patch[2] !== 0x53 ||
    patch[3] !== 0x31
  ) {
    throw new Error('无效的 BPS 补丁头（缺少 BPS1 魔数）/ Invalid BPS1 header');
  }

  const footerStart = patch.length - BPS_FOOTER_LEN;
  const expectedSourceCrc = readU32LE(patch, footerStart)!;
  const expectedTargetCrc = readU32LE(patch, footerStart + 4)!;
  const expectedPatchCrc = readU32LE(patch, footerStart + 8)!;

  const actualPatchCrc = computeCrc32Web(patch.subarray(0, patch.length - 4)) >>> 0;
  if (actualPatchCrc !== expectedPatchCrc) {
    throw new Error(
      `BPS 补丁文件 CRC32 校验失败（期望 ${expectedPatchCrc.toString(16).padStart(8, '0')}，实际 ${actualPatchCrc.toString(16).padStart(8, '0')}）/ BPS patch CRC32 mismatch`,
    );
  }

  const actualSourceCrc = computeCrc32Web(source) >>> 0;
  if (actualSourceCrc !== expectedSourceCrc) {
    throw new Error(
      `BPS 源文件 CRC32 校验失败（期望 ${expectedSourceCrc.toString(16).padStart(8, '0')}，实际 ${actualSourceCrc.toString(16).padStart(8, '0')}）/ BPS source CRC32 mismatch`,
    );
  }

  const state = { pos: 4 };
  const expectedSourceSize = Number(bpsReadNumber(patch, state, footerStart));
  if (expectedSourceSize !== source.length) {
    throw new Error(
      `BPS 源文件大小不匹配（期望 ${expectedSourceSize} B，实际 ${source.length} B）/ BPS source size mismatch`,
    );
  }

  const targetSizeBig = bpsReadNumber(patch, state, footerStart);
  if (targetSizeBig > BigInt(MAX_HEX_EDIT_BYTES)) {
    throw new Error('BPS 目标文件大小超过 128 MB 上限 / BPS target size exceeds 128 MB limit');
  }
  const targetSize = Number(targetSizeBig);

  const metaSizeBig = bpsReadNumber(patch, state, footerStart);
  const metaSize = Number(metaSizeBig);
  if (!Number.isSafeInteger(metaSize) || state.pos + metaSize > footerStart) {
    throw new Error('BPS 元数据越界截断 / Truncated BPS metadata');
  }
  state.pos += metaSize;

  const output = new Uint8Array(targetSize);
  let outPos = 0;
  let sourceRel = 0;
  let targetRel = 0;
  let appliedHunks = 0;

  while (state.pos < footerStart) {
    const actionRaw = bpsReadNumber(patch, state, footerStart);
    const command = Number(actionRaw & 3n);
    const lengthBig = (actionRaw >> 2n) + 1n;
    const length = Number(lengthBig);
    if (!Number.isSafeInteger(length) || length <= 0 || outPos + length > targetSize) {
      throw new Error('BPS 指令输出超出声明的目标文件大小 / BPS output exceeds declared target size');
    }

    if (command === 0) {
      // SourceRead
      if (outPos + length > source.length) {
        throw new Error('BPS SourceRead 超出源文件范围 / BPS SourceRead out of bounds');
      }
      output.set(source.subarray(outPos, outPos + length), outPos);
      outPos += length;
    } else if (command === 1) {
      // TargetRead
      if (state.pos + length > footerStart) {
        throw new Error('BPS TargetRead 数据截断 / Truncated BPS TargetRead payload');
      }
      output.set(patch.subarray(state.pos, state.pos + length), outPos);
      state.pos += length;
      outPos += length;
      appliedHunks++;
    } else if (command === 2) {
      // SourceCopy
      const delta = bpsDecodeSigned(bpsReadNumber(patch, state, footerStart));
      sourceRel += delta;
      if (sourceRel < 0 || sourceRel + length > source.length) {
        throw new Error('BPS SourceCopy 超出源文件范围 / BPS SourceCopy out of bounds');
      }
      output.set(source.subarray(sourceRel, sourceRel + length), outPos);
      sourceRel += length;
      outPos += length;
      appliedHunks++;
    } else {
      // TargetCopy (byte-by-byte for overlapping LZ77-style back-references)
      const delta = bpsDecodeSigned(bpsReadNumber(patch, state, footerStart));
      targetRel += delta;
      if (targetRel < 0 || targetRel >= outPos) {
        throw new Error('BPS TargetCopy 偏移越界 / BPS TargetCopy offset out of bounds');
      }
      for (let k = 0; k < length; k++) {
        if (targetRel >= outPos) {
          throw new Error('BPS TargetCopy 读取越界 / BPS TargetCopy read out of bounds');
        }
        output[outPos++] = output[targetRel++];
      }
      appliedHunks++;
    }
  }

  if (outPos !== targetSize) {
    throw new Error(
      `BPS 输出大小与头部声明不一致（期望 ${targetSize} B，实际 ${outPos} B）/ BPS output size mismatch`,
    );
  }

  const actualTargetCrc = computeCrc32Web(output) >>> 0;
  if (actualTargetCrc !== expectedTargetCrc) {
    throw new Error(
      `BPS 目标文件 CRC32 校验失败（期望 ${expectedTargetCrc.toString(16).padStart(8, '0')}，实际 ${actualTargetCrc.toString(16).padStart(8, '0')}）/ BPS target CRC32 mismatch`,
    );
  }

  return { outputBytes: output, appliedHunks };
}

/**
 * Exports a standard binary diff patch (`'ips'` or `'bps'`) transforming `sourceBytes` into `targetBytes`.
 */
export function exportBinaryPatchWeb(
  sourceBytes: Uint8Array,
  targetBytes: Uint8Array,
  format: BinaryPatchFormatWeb | string = 'bps',
): BinaryPatchExportResultWeb {
  const fmt = String(format ?? 'bps').trim().toLowerCase();
  if (fmt !== 'ips' && fmt !== 'bps') {
    throw new Error(`不支持的补丁格式 '${format}'，仅支持 ips 或 bps / Unsupported patch format '${format}'`);
  }
  const { patchBytes, hunkCount } =
    fmt === 'ips' ? encodeIpsBytes(sourceBytes, targetBytes) : encodeBpsBytes(sourceBytes, targetBytes);

  return {
    format: fmt,
    patchBytes,
    sourceSize: sourceBytes.length,
    targetSize: targetBytes.length,
    patchSize: patchBytes.length,
    hunkCount,
    sourceCrc32: crc32HexSync(sourceBytes),
    targetCrc32: crc32HexSync(targetBytes),
    patchCrc32: crc32HexSync(patchBytes),
    patchSha256: sha256HexSync(patchBytes),
  };
}

/**
 * Auto-detects IPS (`PATCH`) or BPS (`BPS1`) patch format and applies `patchBytes` onto `sourceBytes`.
 */
export function applyBinaryPatchWeb(
  sourceBytes: Uint8Array,
  patchBytes: Uint8Array,
): BinaryPatchApplyResultWeb {
  const isBps =
    patchBytes.length >= 4 &&
    patchBytes[0] === 0x42 &&
    patchBytes[1] === 0x50 &&
    patchBytes[2] === 0x53 &&
    patchBytes[3] === 0x31;
  const isIps =
    patchBytes.length >= 5 &&
    patchBytes[0] === 0x50 &&
    patchBytes[1] === 0x41 &&
    patchBytes[2] === 0x54 &&
    patchBytes[3] === 0x43 &&
    patchBytes[4] === 0x48;

  if (!isBps && !isIps) {
    throw new Error(
      '无法识别的二进制补丁格式（仅支持 PATCH/IPS 或 BPS1）/ Unrecognized binary patch header (expected IPS or BPS1)',
    );
  }

  const format: BinaryPatchFormatWeb = isBps ? 'bps' : 'ips';
  const { outputBytes, appliedHunks } = isBps
    ? decodeBpsBytes(sourceBytes, patchBytes)
    : decodeIpsBytes(sourceBytes, patchBytes);

  return {
    format,
    outputBytes,
    sourceSize: sourceBytes.length,
    outputSize: outputBytes.length,
    appliedHunks,
    crcVerified: isBps,
    outputCrc32: crc32HexSync(outputBytes),
    outputSha256: sha256HexSync(outputBytes),
  };
}

// ============================================================================
// 3. Declarative Custom JSON Binary Struct Template Parser
// ============================================================================

const MAX_CUSTOM_TEMPLATE_FIELDS = 512;
const MAX_CUSTOM_TEMPLATE_JSON_CHARS = 512 * 1024;
const MAX_CUSTOM_TEMPLATE_FIELD_LEN = 1024 * 1024;

type TemplateFieldTypeWeb =
  | 'u8'
  | 'u16'
  | 'u32'
  | 'u64'
  | 'i8'
  | 'i16'
  | 'i32'
  | 'i64'
  | 'f32'
  | 'f64'
  | 'ascii'
  | 'utf8'
  | 'bytes';

const FIXED_TEMPLATE_SIZES: Partial<Record<TemplateFieldTypeWeb, number>> = {
  u8: 1,
  i8: 1,
  u16: 2,
  i16: 2,
  u32: 4,
  i32: 4,
  f32: 4,
  u64: 8,
  i64: 8,
  f64: 8,
};

const VALID_TEMPLATE_TYPES = new Set<string>([
  'u8', 'u16', 'u32', 'u64', 'i8', 'i16', 'i32', 'i64', 'f32', 'f64', 'ascii', 'utf8', 'bytes',
]);

function parseEndianFlag(raw: unknown, fieldCtx: string): boolean {
  if (typeof raw !== 'string') {
    throw new Error(`${fieldCtx} 的 endian 必须为 'le' 或 'be' / Invalid endian`);
  }
  const low = raw.trim().toLowerCase();
  if (low === 'le') return false;
  if (low === 'be') return true;
  throw new Error(`无效的字节序 '${raw}'，仅支持 le 或 be / Invalid endian '${raw}'`);
}

function formatTemplateValueWeb(kind: TemplateFieldTypeWeb, slice: Uint8Array, bigEndian: boolean): string {
  const view = new DataView(slice.buffer, slice.byteOffset, slice.byteLength);
  switch (kind) {
    case 'u8': {
      const v = slice[0];
      return `${v} (0x${v.toString(16).toUpperCase().padStart(2, '0')})`;
    }
    case 'i8':
      return String(view.getInt8(0));
    case 'u16': {
      const v = view.getUint16(0, !bigEndian);
      return `${v} (0x${v.toString(16).toUpperCase().padStart(4, '0')})`;
    }
    case 'i16':
      return String(view.getInt16(0, !bigEndian));
    case 'u32': {
      const v = view.getUint32(0, !bigEndian);
      return `${v} (0x${v.toString(16).toUpperCase().padStart(8, '0')})`;
    }
    case 'i32':
      return String(view.getInt32(0, !bigEndian));
    case 'u64': {
      const v = view.getBigUint64(0, !bigEndian);
      return `${v.toString()} (0x${v.toString(16).toUpperCase().padStart(16, '0')})`;
    }
    case 'i64':
      return view.getBigInt64(0, !bigEndian).toString();
    case 'f32':
      return String(view.getFloat32(0, !bigEndian));
    case 'f64':
      return String(view.getFloat64(0, !bigEndian));
    case 'ascii': {
      let end = slice.length;
      while (end > 0 && slice[end - 1] === 0) end--;
      let out = '';
      for (let i = 0; i < end; i++) {
        const b = slice[i];
        out += b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.';
      }
      return `"${out}"`;
    }
    case 'utf8': {
      let end = slice.length;
      while (end > 0 && slice[end - 1] === 0) end--;
      const text = new TextDecoder('utf-8', { fatal: false }).decode(slice.subarray(0, end));
      return `"${text}"`;
    }
    case 'bytes':
      return formatHexPreview(slice, 32);
  }
}

/**
 * Parses `bytes` using a user-supplied declarative JSON struct template.
 * Enforces max 512 fields and strict offset/length bounds checking.
 */
export function parseBinaryCustomTemplateWeb(
  bytes: Uint8Array,
  templateJson: string,
): BinaryStructureReport {
  if (typeof templateJson !== 'string' || templateJson.length > MAX_CUSTOM_TEMPLATE_JSON_CHARS) {
    throw new Error(
      '自定义模板 JSON 体积超过 512 KB 上限 / Custom template JSON exceeds 512 KB limit',
    );
  }
  let root: unknown;
  try {
    root = JSON.parse(templateJson);
  } catch (err) {
    throw new Error(
      `JSON 模板语法错误 / Invalid custom template JSON: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (!root || typeof root !== 'object' || Array.isArray(root)) {
    throw new Error('自定义模板根节点必须为 JSON 对象 / Custom template root must be a JSON object');
  }
  const obj = root as Record<string, unknown>;
  let formatName = 'Custom Struct Template';
  if (obj.name !== undefined && obj.name !== null) {
    if (typeof obj.name !== 'string') {
      throw new Error("模板字段 'name' 必须为字符串 / Template 'name' must be a string");
    }
    if (obj.name.trim()) formatName = obj.name.trim();
  }
  const defaultBe =
    obj.endian !== undefined && obj.endian !== null ? parseEndianFlag(obj.endian, '模板') : false;

  if (!Array.isArray(obj.fields)) {
    throw new Error("模板必须包含 'fields' 数组 / Template must contain a 'fields' array");
  }
  if (obj.fields.length > MAX_CUSTOM_TEMPLATE_FIELDS) {
    throw new Error(
      `自定义模板字段数量 ${obj.fields.length} 超过上限 ${MAX_CUSTOM_TEMPLATE_FIELDS} / Too many template fields`,
    );
  }

  const nodes: BinaryFieldNode[] = [];
  let cursor = 0;

  for (let idx = 0; idx < obj.fields.length; idx++) {
    const item = obj.fields[idx];
    if (!item || typeof item !== 'object' || Array.isArray(item)) {
      throw new Error(`fields[${idx}] 必须为 JSON 对象 / fields[${idx}] must be an object`);
    }
    const f = item as Record<string, unknown>;
    if (typeof f.name !== 'string' || !f.name.trim()) {
      throw new Error(`fields[${idx}] 缺少非空字符串 'name' / Missing field name`);
    }
    const fname = f.name.trim();
    if (typeof f.type !== 'string' || !VALID_TEMPLATE_TYPES.has(f.type.trim().toLowerCase())) {
      throw new Error(
        `不支持的自定义模板字段类型 '${String(f.type ?? '')}' / Unsupported custom template field type`,
      );
    }
    const kind = f.type.trim().toLowerCase() as TemplateFieldTypeWeb;
    const fieldBe =
      f.endian !== undefined && f.endian !== null
        ? parseEndianFlag(f.endian, `字段 '${fname}'`)
        : defaultBe;

    if (f.offset !== undefined && f.offset !== null) {
      if (typeof f.offset !== 'number' || !Number.isInteger(f.offset) || f.offset < 0) {
        throw new Error(
          `字段 '${fname}' 的 'offset' 必须为非负整数 / Field offset must be a non-negative integer`,
        );
      }
      cursor = f.offset;
    }

    let explicitLen: number | null = null;
    if (f.length !== undefined && f.length !== null) {
      if (typeof f.length !== 'number' || !Number.isInteger(f.length) || f.length < 0) {
        throw new Error(
          `字段 '${fname}' 的 'length' 必须为非负整数 / Field length must be a non-negative integer`,
        );
      }
      if (f.length > MAX_CUSTOM_TEMPLATE_FIELD_LEN) {
        throw new Error(
          `字段 '${fname}' 长度 ${f.length} 超过上限 ${MAX_CUSTOM_TEMPLATE_FIELD_LEN} 字节`,
        );
      }
      explicitLen = f.length;
    }

    const fixed = FIXED_TEMPLATE_SIZES[kind];
    let length: number;
    if (fixed !== undefined) {
      if (explicitLen !== null && explicitLen !== fixed) {
        throw new Error(
          `定长类型 '${kind}' 的 length (${explicitLen}) 必须等于 ${fixed} / Fixed-width type length mismatch`,
        );
      }
      length = fixed;
    } else {
      if (explicitLen === null) {
        throw new Error(
          `变长字段 '${fname}' (${kind}) 必须显式指定 'length' / Variable-length field requires 'length'`,
        );
      }
      length = explicitLen;
    }

    const end = cursor + length;
    if (end > bytes.length) {
      throw new Error(
        `字段 '${fname}' 范围 [0x${cursor.toString(16).toUpperCase()}..0x${end.toString(16).toUpperCase()}) 超出文件大小 ${bytes.length} 字节 / Field '${fname}' out of bounds`,
      );
    }

    const slice = bytes.subarray(cursor, end);
    const valueDisplay = formatTemplateValueWeb(kind, slice, fieldBe);
    nodes.push({
      name: fname,
      offset: cursor,
      length,
      valueDisplay,
      fieldType: kind,
      children: [],
    });
    cursor = end;
  }

  return {
    formatName,
    fileSize: bytes.length,
    nodes,
  };
}

// ============================================================================
// 4. Multi-Architecture Disassembler (`x86_64`, `wasm`, `arm64`)
// ============================================================================

export type DisasmArchWeb = 'x86_64' | 'wasm' | 'arm64';

export interface DisasmInstructionWeb {
  offset: number;
  bytesHex: string;
  mnemonic: string;
  operands: string;
}

function formatBytesHexUpper(bytes: Uint8Array, start: number, end: number): string {
  const parts: string[] = [];
  for (let i = start; i < end; i++) {
    parts.push(bytes[i].toString(16).toUpperCase().padStart(2, '0'));
  }
  return parts.join(' ');
}

function readUleb128Big(bytes: Uint8Array, state: { pos: number }): bigint | null {
  let res = 0n;
  let shift = 0n;
  for (let i = 0; i < 10; i++) {
    if (state.pos >= bytes.length) return null;
    const b = bytes[state.pos++];
    res |= BigInt(b & 0x7f) << shift;
    if ((b & 0x80) === 0) return res;
    shift += 7n;
  }
  return null;
}

function readSleb128Big(bytes: Uint8Array, state: { pos: number }, bits: number): bigint | null {
  let res = 0n;
  let shift = 0n;
  const maxBytes = Math.ceil(bits / 7);
  for (let i = 0; i < maxBytes; i++) {
    if (state.pos >= bytes.length) return null;
    const b = bytes[state.pos++];
    res |= BigInt(b & 0x7f) << shift;
    shift += 7n;
    if ((b & 0x80) === 0) {
      if (shift < 64n && (b & 0x40) !== 0) {
        res |= (~0n) << shift;
      }
      return BigInt.asIntN(bits > 32 ? 64 : 32, res);
    }
  }
  return null;
}

const WASM_ZERO_ARG_OPCODES: Record<number, string> = {
  0x00: 'unreachable', 0x01: 'nop', 0x05: 'else', 0x0b: 'end', 0x0f: 'return',
  0x1a: 'drop', 0x1b: 'select',
  0x45: 'i32.eqz', 0x46: 'i32.eq', 0x47: 'i32.ne', 0x48: 'i32.lt_s', 0x49: 'i32.lt_u',
  0x4a: 'i32.gt_s', 0x4b: 'i32.gt_u', 0x4c: 'i32.le_s', 0x4d: 'i32.le_u', 0x4e: 'i32.ge_s', 0x4f: 'i32.ge_u',
  0x50: 'i64.eqz', 0x51: 'i64.eq', 0x52: 'i64.ne', 0x53: 'i64.lt_s', 0x54: 'i64.lt_u',
  0x55: 'i64.gt_s', 0x56: 'i64.gt_u', 0x57: 'i64.le_s', 0x58: 'i64.le_u', 0x59: 'i64.ge_s', 0x5a: 'i64.ge_u',
  0x5b: 'f32.eq', 0x5c: 'f32.ne', 0x5d: 'f32.lt', 0x5e: 'f32.gt', 0x5f: 'f32.le', 0x60: 'f32.ge',
  0x61: 'f64.eq', 0x62: 'f64.ne', 0x63: 'f64.lt', 0x64: 'f64.gt', 0x65: 'f64.le', 0x66: 'f64.ge',
  0x67: 'i32.clz', 0x68: 'i32.ctz', 0x69: 'i32.popcnt', 0x6a: 'i32.add', 0x6b: 'i32.sub',
  0x6c: 'i32.mul', 0x6d: 'i32.div_s', 0x6e: 'i32.div_u', 0x6f: 'i32.rem_s', 0x70: 'i32.rem_u',
  0x71: 'i32.and', 0x72: 'i32.or', 0x73: 'i32.xor', 0x74: 'i32.shl', 0x75: 'i32.shr_s',
  0x76: 'i32.shr_u', 0x77: 'i32.rotl', 0x78: 'i32.rotr',
  0x79: 'i64.clz', 0x7a: 'i64.ctz', 0x7b: 'i64.popcnt', 0x7c: 'i64.add', 0x7d: 'i64.sub',
  0x7e: 'i64.mul', 0x7f: 'i64.div_s', 0x80: 'i64.div_u', 0x81: 'i64.rem_s', 0x82: 'i64.rem_u',
  0x83: 'i64.and', 0x84: 'i64.or', 0x85: 'i64.xor', 0x86: 'i64.shl', 0x87: 'i64.shr_s',
  0x88: 'i64.shr_u', 0x89: 'i64.rotl', 0x8a: 'i64.rotr',
  0x8b: 'f32.abs', 0x8c: 'f32.neg', 0x8d: 'f32.ceil', 0x8e: 'f32.floor', 0x8f: 'f32.trunc',
  0x90: 'f32.nearest', 0x91: 'f32.sqrt', 0x92: 'f32.add', 0x93: 'f32.sub', 0x94: 'f32.mul',
  0x95: 'f32.div', 0x96: 'f32.min', 0x97: 'f32.max', 0x98: 'f32.copysign',
  0x99: 'f64.abs', 0x9a: 'f64.neg', 0x9b: 'f64.ceil', 0x9c: 'f64.floor', 0x9d: 'f64.trunc',
  0x9e: 'f64.nearest', 0x9f: 'f64.sqrt', 0xa0: 'f64.add', 0xa1: 'f64.sub', 0xa2: 'f64.mul',
  0xa3: 'f64.div', 0xa4: 'f64.min', 0xa5: 'f64.max', 0xa6: 'f64.copysign',
  0xa7: 'i32.wrap_i64', 0xa8: 'i32.trunc_f32_s', 0xa9: 'i32.trunc_f32_u',
  0xaa: 'i32.trunc_f64_s', 0xab: 'i32.trunc_f64_u', 0xac: 'i64.extend_i32_s',
  0xad: 'i64.extend_i32_u', 0xae: 'i64.trunc_f32_s', 0xaf: 'i64.trunc_f32_u',
  0xb0: 'i64.trunc_f64_s', 0xb1: 'i64.trunc_f64_u', 0xb2: 'f32.convert_i32_s',
  0xb3: 'f32.convert_i32_u', 0xb4: 'f32.convert_i64_s', 0xb5: 'f32.convert_i64_u',
  0xb6: 'f32.demote_f64', 0xb7: 'f64.convert_i32_s', 0xb8: 'f64.convert_i32_u',
  0xb9: 'f64.convert_i64_s', 0xba: 'f64.convert_i64_u', 0xbb: 'f64.promote_f32',
  0xbc: 'i32.reinterpret_f32', 0xbd: 'i64.reinterpret_f64', 0xbe: 'f32.reinterpret_i32',
  0xbf: 'f64.reinterpret_i64', 0xc0: 'i32.extend8_s', 0xc1: 'i32.extend16_s',
  0xc2: 'i64.extend8_s', 0xc3: 'i64.extend16_s', 0xc4: 'i64.extend32_s',
};

const WASM_MEM_OPCODES: Record<number, string> = {
  0x28: 'i32.load', 0x29: 'i64.load', 0x2a: 'f32.load', 0x2b: 'f64.load',
  0x2c: 'i32.load8_s', 0x2d: 'i32.load8_u', 0x2e: 'i32.load16_s', 0x2f: 'i32.load16_u',
  0x30: 'i64.load8_s', 0x31: 'i64.load8_u', 0x32: 'i64.load16_s', 0x33: 'i64.load16_u',
  0x34: 'i64.load32_s', 0x35: 'i64.load32_u',
  0x36: 'i32.store', 0x37: 'i64.store', 0x38: 'f32.store', 0x39: 'f64.store',
  0x3a: 'i32.store8', 0x3b: 'i32.store16', 0x3c: 'i64.store8', 0x3d: 'i64.store16', 0x3e: 'i64.store32',
};

function decodeWasmBlockType(bytes: Uint8Array, state: { pos: number }): string | null {
  if (state.pos >= bytes.length) return null;
  const b = bytes[state.pos];
  if (b === 0x40) { state.pos++; return ''; }
  if (b === 0x7f) { state.pos++; return '(result i32)'; }
  if (b === 0x7e) { state.pos++; return '(result i64)'; }
  if (b === 0x7d) { state.pos++; return '(result f32)'; }
  if (b === 0x7c) { state.pos++; return '(result f64)'; }
  const idx = readSleb128Big(bytes, state, 33);
  return idx !== null ? `(type ${idx.toString()})` : null;
}

function decodeOneWasm(bytes: Uint8Array, start: number): [number, string, string] | null {
  if (start >= bytes.length) return null;
  const op = bytes[start];
  const state = { pos: start + 1 };

  const zeroM = WASM_ZERO_ARG_OPCODES[op];
  if (zeroM !== undefined) return [state.pos, zeroM, ''];

  const memM = WASM_MEM_OPCODES[op];
  if (memM !== undefined) {
    const align = readUleb128Big(bytes, state);
    if (align === null) return null;
    const off = readUleb128Big(bytes, state);
    if (off === null) return null;
    const arg =
      off === 0n && align === 0n
        ? ''
        : off === 0n
          ? `align=${align.toString()}`
          : `offset=${off.toString()} align=${align.toString()}`;
    return [state.pos, memM, arg];
  }

  switch (op) {
    case 0x02:
    case 0x03:
    case 0x04: {
      const bt = decodeWasmBlockType(bytes, state);
      if (bt === null) return null;
      return [state.pos, op === 0x02 ? 'block' : op === 0x03 ? 'loop' : 'if', bt];
    }
    case 0x0c:
    case 0x0d:
    case 0x10:
    case 0x20:
    case 0x21:
    case 0x22:
    case 0x23:
    case 0x24:
    case 0x3f:
    case 0x40: {
      const idx = readUleb128Big(bytes, state);
      if (idx === null) return null;
      const mnemMap: Record<number, string> = {
        0x0c: 'br', 0x0d: 'br_if', 0x10: 'call', 0x20: 'local.get', 0x21: 'local.set',
        0x22: 'local.tee', 0x23: 'global.get', 0x24: 'global.set',
        0x3f: 'memory.size', 0x40: 'memory.grow',
      };
      return [state.pos, mnemMap[op], idx.toString()];
    }
    case 0x0e: {
      const countBig = readUleb128Big(bytes, state);
      if (countBig === null || countBig > 256n) return null;
      const count = Number(countBig);
      const targets: string[] = [];
      for (let i = 0; i < count; i++) {
        const t = readUleb128Big(bytes, state);
        if (t === null) return null;
        targets.push(t.toString());
      }
      const def = readUleb128Big(bytes, state);
      if (def === null) return null;
      targets.push(`default=${def.toString()}`);
      return [state.pos, 'br_table', targets.join(' ')];
    }
    case 0x11: {
      const typeIdx = readUleb128Big(bytes, state);
      const tableIdx = readUleb128Big(bytes, state);
      if (typeIdx === null || tableIdx === null) return null;
      return [state.pos, 'call_indirect', `(type ${typeIdx.toString()}) table=${tableIdx.toString()}`];
    }
    case 0x41: {
      const val = readSleb128Big(bytes, state, 32);
      return val !== null ? [state.pos, 'i32.const', val.toString()] : null;
    }
    case 0x42: {
      const val = readSleb128Big(bytes, state, 64);
      return val !== null ? [state.pos, 'i64.const', val.toString()] : null;
    }
    case 0x43: {
      if (state.pos + 4 > bytes.length) return null;
      const v = new DataView(bytes.buffer, bytes.byteOffset + state.pos, 4).getFloat32(0, true);
      state.pos += 4;
      return [state.pos, 'f32.const', String(v)];
    }
    case 0x44: {
      if (state.pos + 8 > bytes.length) return null;
      const v = new DataView(bytes.buffer, bytes.byteOffset + state.pos, 8).getFloat64(0, true);
      state.pos += 8;
      return [state.pos, 'f64.const', String(v)];
    }
    default:
      return null;
  }
}

function disasmWasm(bytes: Uint8Array, baseOffset: number, maxInsns: number): DisasmInstructionWeb[] {
  const out: DisasmInstructionWeb[] = [];
  let pos = 0;
  while (pos < bytes.length && out.length < maxInsns) {
    const decoded = decodeOneWasm(bytes, pos);
    if (decoded) {
      const [next, mnemonic, operands] = decoded;
      out.push({
        offset: baseOffset + pos,
        bytesHex: formatBytesHexUpper(bytes, pos, next),
        mnemonic,
        operands,
      });
      pos = next;
    } else {
      const b = bytes[pos];
      out.push({
        offset: baseOffset + pos,
        bytesHex: b.toString(16).toUpperCase().padStart(2, '0'),
        mnemonic: '.byte',
        operands: `0x${b.toString(16).padStart(2, '0')}`,
      });
      pos++;
    }
  }
  return out;
}

// --- x86_64 Disassembler ---

const REG64 = [
  'rax', 'rcx', 'rdx', 'rbx', 'rsp', 'rbp', 'rsi', 'rdi',
  'r8', 'r9', 'r10', 'r11', 'r12', 'r13', 'r14', 'r15',
] as const;
const REG32 = [
  'eax', 'ecx', 'edx', 'ebx', 'esp', 'ebp', 'esi', 'edi',
  'r8d', 'r9d', 'r10d', 'r11d', 'r12d', 'r13d', 'r14d', 'r15d',
] as const;
const REG16 = [
  'ax', 'cx', 'dx', 'bx', 'sp', 'bp', 'si', 'di',
  'r8w', 'r9w', 'r10w', 'r11w', 'r12w', 'r13w', 'r14w', 'r15w',
] as const;
const LEGACY8 = ['al', 'cl', 'dl', 'bl', 'ah', 'ch', 'dh', 'bh'] as const;
const REX8 = [
  'al', 'cl', 'dl', 'bl', 'spl', 'bpl', 'sil', 'dil',
  'r8b', 'r9b', 'r10b', 'r11b', 'r12b', 'r13b', 'r14b', 'r15b',
] as const;
const JCC_NAMES = [
  'jo', 'jno', 'jb', 'jae', 'je', 'jne', 'jbe', 'ja',
  'js', 'jns', 'jp', 'jnp', 'jl', 'jge', 'jle', 'jg',
] as const;
const GRP1_NAMES = ['add', 'or', 'adc', 'sbb', 'and', 'sub', 'xor', 'cmp'] as const;

interface X86Prefix {
  hasRex: boolean;
  rexW: boolean;
  rexR: boolean;
  rexX: boolean;
  rexB: boolean;
  opSize16: boolean;
}

function x86RegName(pfx: X86Prefix, idx: number): string {
  const i = idx & 0x0f;
  return pfx.rexW ? REG64[i] : pfx.opSize16 ? REG16[i] : REG32[i];
}

function x86Reg8Name(pfx: X86Prefix, idx: number): string {
  return pfx.hasRex ? REX8[idx & 0x0f] : LEGACY8[idx & 0x07];
}

function formatSignedHexDisp(disp: number): string {
  return disp < 0 ? `- 0x${Math.abs(disp).toString(16)}` : `+ 0x${disp.toString(16)}`;
}

function readI8(bytes: Uint8Array, pos: number): number {
  const b = bytes[pos];
  return b >= 0x80 ? b - 0x100 : b;
}

function readI32LEAt(bytes: Uint8Array, state: { pos: number }): number | null {
  if (state.pos + 4 > bytes.length) return null;
  const v = new DataView(bytes.buffer, bytes.byteOffset + state.pos, 4).getInt32(0, true);
  state.pos += 4;
  return v;
}

function readU64LEAt(bytes: Uint8Array, state: { pos: number }): bigint | null {
  if (state.pos + 8 > bytes.length) return null;
  const v = new DataView(bytes.buffer, bytes.byteOffset + state.pos, 8).getBigUint64(0, true);
  state.pos += 8;
  return v;
}

function decodeModRm(
  bytes: Uint8Array,
  state: { pos: number },
  pfx: X86Prefix,
  rmIs8Bit: boolean,
): [number, string] | null {
  if (state.pos >= bytes.length) return null;
  const modrm = bytes[state.pos++];
  const md = modrm >>> 6;
  const reg = ((modrm >>> 3) & 7) | (pfx.rexR ? 8 : 0);
  const rmLow = modrm & 7;
  const rm = rmLow | (pfx.rexB ? 8 : 0);

  if (md === 3) {
    return [reg, rmIs8Bit ? x86Reg8Name(pfx, rm) : x86RegName(pfx, rm)];
  }

  let baseExpr = '';
  let forceDisp32 = false;

  if (rmLow === 4) {
    if (state.pos >= bytes.length) return null;
    const sib = bytes[state.pos++];
    const scale = 1 << (sib >>> 6);
    const idxFull = ((sib >>> 3) & 7) | (pfx.rexX ? 8 : 0);
    const baseLow = sib & 7;
    const baseFull = baseLow | (pfx.rexB ? 8 : 0);

    if (md === 0 && baseLow === 5) {
      forceDisp32 = true;
    } else {
      baseExpr = REG64[baseFull];
    }
    if (idxFull !== 4) {
      if (baseExpr) baseExpr += ' + ';
      baseExpr += REG64[idxFull];
      if (scale > 1) baseExpr += `*${scale}`;
    }
  } else if (md === 0 && rmLow === 5) {
    const disp = readI32LEAt(bytes, state);
    if (disp === null) return null;
    return [reg, `[rip ${formatSignedHexDisp(disp)}]`];
  } else {
    baseExpr = REG64[rm];
  }

  let dispOpt: number | null = null;
  if (md === 1) {
    if (state.pos >= bytes.length) return null;
    dispOpt = readI8(bytes, state.pos++);
  } else if (md === 2 || forceDisp32) {
    dispOpt = readI32LEAt(bytes, state);
    if (dispOpt === null) return null;
  }

  let mem: string;
  if (!baseExpr) {
    mem = dispOpt !== null ? `[0x${(BigInt.asUintN(64, BigInt(dispOpt))).toString(16)}]` : '[0x0]';
  } else if (dispOpt === null || dispOpt === 0) {
    mem = `[${baseExpr}]`;
  } else {
    mem = `[${baseExpr} ${formatSignedHexDisp(dispOpt)}]`;
  }
  return [reg, mem];
}

function addTargetHex(baseOffset: number, pos: number, rel: number): string {
  const target = BigInt.asUintN(64, BigInt(baseOffset) + BigInt(pos) + BigInt(rel));
  return `0x${target.toString(16)}`;
}

function decodeOneX8664(
  bytes: Uint8Array,
  start: number,
  baseOffset: number,
): [number, string, string] | null {
  if (
    start + 4 <= bytes.length &&
    bytes[start] === 0xf3 &&
    bytes[start + 1] === 0x0f &&
    bytes[start + 2] === 0x1e &&
    bytes[start + 3] === 0xfa
  ) {
    return [start + 4, 'endbr64', ''];
  }
  if (start + 2 <= bytes.length && bytes[start] === 0xf3 && bytes[start + 1] === 0x90) {
    return [start + 2, 'pause', ''];
  }
  if (start + 2 <= bytes.length && bytes[start] === 0xf3 && bytes[start + 1] === 0xc3) {
    return [start + 2, 'ret', ''];
  }

  const state = { pos: start };
  const pfx: X86Prefix = {
    hasRex: false, rexW: false, rexR: false, rexX: false, rexB: false, opSize16: false,
  };

  if (state.pos < bytes.length && bytes[state.pos] === 0x66) {
    pfx.opSize16 = true;
    state.pos++;
  }
  if (state.pos < bytes.length && bytes[state.pos] >= 0x40 && bytes[state.pos] <= 0x4f) {
    const b = bytes[state.pos++];
    pfx.hasRex = true;
    pfx.rexW = (b & 0x08) !== 0;
    pfx.rexR = (b & 0x04) !== 0;
    pfx.rexX = (b & 0x02) !== 0;
    pfx.rexB = (b & 0x01) !== 0;
  }
  if (state.pos >= bytes.length) return null;
  const op = bytes[state.pos++];

  if (op === 0x90) return [state.pos, 'nop', ''];
  if (op === 0xc3) return [state.pos, 'ret', ''];
  if (op === 0xc9) return [state.pos, 'leave', ''];
  if (op === 0xcc) return [state.pos, 'int3', ''];
  if (op === 0xcd) {
    if (state.pos >= bytes.length) return null;
    const imm = bytes[state.pos++];
    return [state.pos, 'int', `0x${imm.toString(16).padStart(2, '0')}`];
  }
  if (op === 0xc2) {
    if (state.pos + 2 > bytes.length) return null;
    const imm = bytes[state.pos] | (bytes[state.pos + 1] << 8);
    state.pos += 2;
    return [state.pos, 'ret', `0x${imm.toString(16)}`];
  }
  if (op >= 0x50 && op <= 0x57) {
    const r = (op - 0x50) | (pfx.rexB ? 8 : 0);
    return [state.pos, 'push', REG64[r]];
  }
  if (op >= 0x58 && op <= 0x5f) {
    const r = (op - 0x58) | (pfx.rexB ? 8 : 0);
    return [state.pos, 'pop', REG64[r]];
  }
  if (op === 0x68) {
    const imm = readI32LEAt(bytes, state);
    if (imm === null) return null;
    return [state.pos, 'push', `0x${(imm >>> 0).toString(16)}`];
  }
  if (op === 0x6a) {
    if (state.pos >= bytes.length) return null;
    const imm = bytes[state.pos++];
    return [state.pos, 'push', `0x${imm.toString(16)}`];
  }
  if (op >= 0xb8 && op <= 0xbf) {
    const r = (op - 0xb8) | (pfx.rexB ? 8 : 0);
    if (pfx.rexW) {
      const imm = readU64LEAt(bytes, state);
      if (imm === null) return null;
      return [state.pos, 'mov', `${REG64[r]}, 0x${imm.toString(16)}`];
    }
    const imm = readI32LEAt(bytes, state);
    if (imm === null) return null;
    return [state.pos, 'mov', `${x86RegName(pfx, r)}, 0x${(imm >>> 0).toString(16)}`];
  }
  if (op === 0x89) {
    const m = decodeModRm(bytes, state, pfx, false);
    return m ? [state.pos, 'mov', `${m[1]}, ${x86RegName(pfx, m[0])}`] : null;
  }
  if (op === 0x8b) {
    const m = decodeModRm(bytes, state, pfx, false);
    return m ? [state.pos, 'mov', `${x86RegName(pfx, m[0])}, ${m[1]}`] : null;
  }
  if (op === 0x8d) {
    const m = decodeModRm(bytes, state, pfx, false);
    return m ? [state.pos, 'lea', `${x86RegName(pfx, m[0])}, ${m[1]}`] : null;
  }
  if (op === 0xc7) {
    const m = decodeModRm(bytes, state, pfx, false);
    if (!m || (m[0] & 7) !== 0) return null;
    const imm = readI32LEAt(bytes, state);
    if (imm === null) return null;
    return [state.pos, 'mov', `${m[1]}, 0x${(imm >>> 0).toString(16)}`];
  }
  if (
    op === 0x01 || op === 0x09 || op === 0x21 || op === 0x29 ||
    op === 0x31 || op === 0x39 || op === 0x85
  ) {
    const map: Record<number, string> = {
      0x01: 'add', 0x09: 'or', 0x21: 'and', 0x29: 'sub', 0x31: 'xor', 0x39: 'cmp', 0x85: 'test',
    };
    const m = decodeModRm(bytes, state, pfx, false);
    return m ? [state.pos, map[op], `${m[1]}, ${x86RegName(pfx, m[0])}`] : null;
  }
  if (op === 0x03 || op === 0x0b || op === 0x23 || op === 0x2b || op === 0x33 || op === 0x3b) {
    const map: Record<number, string> = {
      0x03: 'add', 0x0b: 'or', 0x23: 'and', 0x2b: 'sub', 0x33: 'xor', 0x3b: 'cmp',
    };
    const m = decodeModRm(bytes, state, pfx, false);
    return m ? [state.pos, map[op], `${x86RegName(pfx, m[0])}, ${m[1]}`] : null;
  }
  if (op === 0x05 || op === 0x0d || op === 0x25 || op === 0x2d || op === 0x35 || op === 0x3d) {
    const map: Record<number, string> = {
      0x05: 'add', 0x0d: 'or', 0x25: 'and', 0x2d: 'sub', 0x35: 'xor', 0x3d: 'cmp',
    };
    const imm = readI32LEAt(bytes, state);
    if (imm === null) return null;
    return [state.pos, map[op], `${x86RegName(pfx, 0)}, 0x${(imm >>> 0).toString(16)}`];
  }
  if (op === 0x81) {
    const m = decodeModRm(bytes, state, pfx, false);
    if (!m) return null;
    const imm = readI32LEAt(bytes, state);
    if (imm === null) return null;
    return [state.pos, GRP1_NAMES[m[0] & 7], `${m[1]}, 0x${(imm >>> 0).toString(16)}`];
  }
  if (op === 0x83) {
    const m = decodeModRm(bytes, state, pfx, false);
    if (!m || state.pos >= bytes.length) return null;
    const imm = readI8(bytes, state.pos++);
    const immStr = imm < 0 ? `-0x${Math.abs(imm).toString(16)}` : `0x${imm.toString(16)}`;
    return [state.pos, GRP1_NAMES[m[0] & 7], `${m[1]}, ${immStr}`];
  }
  if (op === 0xe8 || op === 0xe9) {
    const rel = readI32LEAt(bytes, state);
    if (rel === null) return null;
    return [state.pos, op === 0xe8 ? 'call' : 'jmp', addTargetHex(baseOffset, state.pos, rel)];
  }
  if (op === 0xeb) {
    if (state.pos >= bytes.length) return null;
    const rel = readI8(bytes, state.pos++);
    return [state.pos, 'jmp', addTargetHex(baseOffset, state.pos, rel)];
  }
  if (op >= 0x70 && op <= 0x7f) {
    if (state.pos >= bytes.length) return null;
    const rel = readI8(bytes, state.pos++);
    return [state.pos, JCC_NAMES[op - 0x70], addTargetHex(baseOffset, state.pos, rel)];
  }
  if (op === 0xff) {
    const pfx64: X86Prefix = { ...pfx, rexW: true };
    const m = decodeModRm(bytes, state, pfx64, false);
    if (!m) return null;
    const ext = m[0] & 7;
    if (ext === 2) return [state.pos, 'call', m[1]];
    if (ext === 4) return [state.pos, 'jmp', m[1]];
    if (ext === 6) return [state.pos, 'push', m[1]];
    return null;
  }
  if (op === 0x0f) {
    if (state.pos >= bytes.length) return null;
    const op2 = bytes[state.pos++];
    if (op2 === 0x05) return [state.pos, 'syscall', ''];
    if (op2 === 0x0b) return [state.pos, 'ud2', ''];
    if (op2 === 0x1f) {
      const m = decodeModRm(bytes, state, pfx, false);
      return m ? [state.pos, 'nop', m[1]] : null;
    }
    if (op2 >= 0x80 && op2 <= 0x8f) {
      const rel = readI32LEAt(bytes, state);
      if (rel === null) return null;
      return [state.pos, JCC_NAMES[op2 - 0x80], addTargetHex(baseOffset, state.pos, rel)];
    }
    if (op2 === 0xaf) {
      const m = decodeModRm(bytes, state, pfx, false);
      return m ? [state.pos, 'imul', `${x86RegName(pfx, m[0])}, ${m[1]}`] : null;
    }
    if (op2 === 0xb6 || op2 === 0xbe) {
      const m = decodeModRm(bytes, state, pfx, true);
      return m ? [state.pos, op2 === 0xb6 ? 'movzx' : 'movsx', `${x86RegName(pfx, m[0])}, ${m[1]}`] : null;
    }
  }
  return null;
}

function disasmX8664(bytes: Uint8Array, baseOffset: number, maxInsns: number): DisasmInstructionWeb[] {
  const out: DisasmInstructionWeb[] = [];
  let pos = 0;
  while (pos < bytes.length && out.length < maxInsns) {
    const decoded = decodeOneX8664(bytes, pos, baseOffset);
    if (decoded) {
      const [next, mnemonic, operands] = decoded;
      out.push({
        offset: baseOffset + pos,
        bytesHex: formatBytesHexUpper(bytes, pos, next),
        mnemonic,
        operands,
      });
      pos = next;
    } else {
      const b = bytes[pos];
      out.push({
        offset: baseOffset + pos,
        bytesHex: b.toString(16).toUpperCase().padStart(2, '0'),
        mnemonic: '.byte',
        operands: `0x${b.toString(16).padStart(2, '0')}`,
      });
      pos++;
    }
  }
  return out;
}

// --- ARM64 (AArch64) Disassembler ---

const ARM64_CONDS = [
  'eq', 'ne', 'cs', 'cc', 'mi', 'pl', 'vs', 'vc',
  'hi', 'ls', 'ge', 'lt', 'gt', 'le', 'al', 'nv',
] as const;

function arm64Reg(reg: number, is64: boolean, spFor31: boolean): string {
  if (reg === 31) {
    return is64 ? (spFor31 ? 'sp' : 'xzr') : (spFor31 ? 'wsp' : 'wzr');
  }
  return is64 ? `x${reg}` : `w${reg}`;
}

function signExtendBits(val: number, bits: number): bigint {
  return BigInt.asIntN(bits, BigInt(val >>> 0));
}

function formatArm64SignedImm(imm: bigint): string {
  return imm < 0n ? `#-0x${(-imm).toString(16)}` : `#0x${imm.toString(16)}`;
}

function decodeOneArm64(word: number, pc: number): [string, string] {
  const w = word >>> 0;
  const pcBig = BigInt(pc);

  if (w === 0xd503201f) return ['nop', ''];
  if (((w & 0xfffffc1f) >>> 0) === 0xd65f0000) {
    const rn = (w >>> 5) & 0x1f;
    return rn === 30 ? ['ret', ''] : ['ret', arm64Reg(rn, true, false)];
  }
  if (((w & 0xfffffc1f) >>> 0) === 0xd61f0000) {
    return ['br', arm64Reg((w >>> 5) & 0x1f, true, false)];
  }
  if (((w & 0xfffffc1f) >>> 0) === 0xd63f0000) {
    return ['blr', arm64Reg((w >>> 5) & 0x1f, true, false)];
  }
  if (((w & 0xffe0001f) >>> 0) === 0xd4000001) {
    return ['svc', `#0x${((w >>> 5) & 0xffff).toString(16)}`];
  }
  if (((w & 0xffe0001f) >>> 0) === 0xd4200000) {
    return ['brk', `#0x${((w >>> 5) & 0xffff).toString(16)}`];
  }
  // B / BL
  if (((w & 0x7c000000) >>> 0) === 0x14000000) {
    const isLink = (w & 0x80000000) !== 0;
    const imm26 = signExtendBits(w & 0x03ffffff, 26) << 2n;
    const target = BigInt.asUintN(64, pcBig + imm26);
    return [isLink ? 'bl' : 'b', `0x${target.toString(16)}`];
  }
  // B.cond
  if (((w & 0xff000010) >>> 0) === 0x54000000) {
    const cond = ARM64_CONDS[w & 0x0f];
    const imm19 = signExtendBits((w >>> 5) & 0x7ffff, 19) << 2n;
    const target = BigInt.asUintN(64, pcBig + imm19);
    return [`b.${cond}`, `0x${target.toString(16)}`];
  }
  // CBZ / CBNZ
  if (((w & 0x7e000000) >>> 0) === 0x34000000) {
    const is64 = (w & 0x80000000) !== 0;
    const isNz = (w & 0x01000000) !== 0;
    const rt = w & 0x1f;
    const imm19 = signExtendBits((w >>> 5) & 0x7ffff, 19) << 2n;
    const target = BigInt.asUintN(64, pcBig + imm19);
    return [isNz ? 'cbnz' : 'cbz', `${arm64Reg(rt, is64, false)}, 0x${target.toString(16)}`];
  }
  // ADRP / ADR
  if (((w & 0x1f000000) >>> 0) === 0x10000000) {
    const isPage = (w & 0x80000000) !== 0;
    const immlo = (w >>> 29) & 0x3;
    const immhi = (w >>> 5) & 0x7ffff;
    const imm21 = signExtendBits(((immhi << 2) | immlo) >>> 0, 21);
    const rd = w & 0x1f;
    const target = isPage
      ? BigInt.asUintN(64, (pcBig & ~0xfffn) + (imm21 << 12n))
      : BigInt.asUintN(64, pcBig + imm21);
    return [isPage ? 'adrp' : 'adr', `${arm64Reg(rd, true, false)}, 0x${target.toString(16)}`];
  }
  // MOVZ / MOVN / MOVK
  if (((w & 0x1f800000) >>> 0) === 0x12800000) {
    const is64 = (w & 0x80000000) !== 0;
    const opc = (w >>> 29) & 0x3;
    const hw = (w >>> 21) & 0x3;
    const imm16 = (w >>> 5) & 0xffff;
    const rd = w & 0x1f;
    if ((is64 || hw < 2) && (opc === 0 || opc === 2 || opc === 3)) {
      const mnem = opc === 0 ? 'movn' : opc === 2 ? 'movz' : 'movk';
      const shift = hw * 16;
      const ops =
        shift === 0
          ? `${arm64Reg(rd, is64, false)}, #0x${imm16.toString(16)}`
          : `${arm64Reg(rd, is64, false)}, #0x${imm16.toString(16)}, lsl #${shift}`;
      return [mnem, ops];
    }
  }
  // ADD / ADDS / SUB / SUBS (immediate)
  if (((w & 0x1f000000) >>> 0) === 0x11000000) {
    const is64 = (w & 0x80000000) !== 0;
    const isSub = (w & 0x40000000) !== 0;
    const setFlags = (w & 0x20000000) !== 0;
    const sh = (w >>> 22) & 0x3;
    if (sh <= 1) {
      const imm12 = (w >>> 10) & 0xfff;
      const rn = (w >>> 5) & 0x1f;
      const rd = w & 0x1f;
      const mnem = isSub ? (setFlags ? 'subs' : 'sub') : setFlags ? 'adds' : 'add';
      const rdStr = arm64Reg(rd, is64, !setFlags);
      const rnStr = arm64Reg(rn, is64, true);
      const ops =
        sh === 1
          ? `${rdStr}, ${rnStr}, #0x${imm12.toString(16)}, lsl #12`
          : `${rdStr}, ${rnStr}, #0x${imm12.toString(16)}`;
      return [mnem, ops];
    }
  }
  // MOV register alias (ORR Rd, XZR, Rm)
  if (((w & 0x7fe0ffe0) >>> 0) === 0x2a0003e0) {
    const is64 = (w & 0x80000000) !== 0;
    const rm = (w >>> 16) & 0x1f;
    const rd = w & 0x1f;
    return ['mov', `${arm64Reg(rd, is64, false)}, ${arm64Reg(rm, is64, false)}`];
  }
  // LDR / STR (unsigned immediate offset)
  if (((w & 0x3f000000) >>> 0) === 0x39000000) {
    const size = (w >>> 30) & 0x3;
    const opc = (w >>> 22) & 0x3;
    if (opc <= 1) {
      const isLoad = opc === 1;
      const is64 = size === 3;
      const imm = ((w >>> 10) & 0xfff) * (1 << size);
      const rn = (w >>> 5) & 0x1f;
      const rt = w & 0x1f;
      const mnem = isLoad
        ? size === 0
          ? 'ldrb'
          : size === 1
            ? 'ldrh'
            : 'ldr'
        : size === 0
          ? 'strb'
          : size === 1
            ? 'strh'
            : 'str';
      const rtStr = arm64Reg(rt, is64, false);
      const rnStr = arm64Reg(rn, true, true);
      const addr = imm === 0 ? `[${rnStr}]` : `[${rnStr}, #0x${imm.toString(16)}]`;
      return [mnem, `${rtStr}, ${addr}`];
    }
  }
  // STP / LDP
  if (((w & 0x3c000000) >>> 0) === 0x28000000) {
    const opc = (w >>> 30) & 0x3;
    const mode = (w >>> 23) & 0x7;
    const isLoad = (w & 0x00400000) !== 0;
    if ((opc === 0 || opc === 2) && mode >= 1 && mode <= 3) {
      const is64 = opc === 2;
      const scale = is64 ? 8n : 4n;
      const imm = signExtendBits((w >>> 15) & 0x7f, 7) * scale;
      const rt2 = (w >>> 10) & 0x1f;
      const rn = (w >>> 5) & 0x1f;
      const rt = w & 0x1f;
      const mnem = isLoad ? 'ldp' : 'stp';
      const rtS = arm64Reg(rt, is64, false);
      const rt2S = arm64Reg(rt2, is64, false);
      const rnS = arm64Reg(rn, true, true);
      const addr =
        mode === 1
          ? `[${rnS}], ${formatArm64SignedImm(imm)}`
          : mode === 2
            ? imm === 0n
              ? `[${rnS}]`
              : `[${rnS}, ${formatArm64SignedImm(imm)}]`
            : `[${rnS}, ${formatArm64SignedImm(imm)}]!`;
      return [mnem, `${rtS}, ${rt2S}, ${addr}`];
    }
  }

  return ['.word', `0x${w.toString(16).padStart(8, '0')}`];
}

function disasmArm64(bytes: Uint8Array, baseOffset: number, maxInsns: number): DisasmInstructionWeb[] {
  const out: DisasmInstructionWeb[] = [];
  let pos = 0;
  while (pos < bytes.length && out.length < maxInsns) {
    if (pos + 4 <= bytes.length) {
      const word =
        (bytes[pos] | (bytes[pos + 1] << 8) | (bytes[pos + 2] << 16) | (bytes[pos + 3] << 24)) >>> 0;
      const pc = baseOffset + pos;
      const [mnemonic, operands] = decodeOneArm64(word, pc);
      out.push({
        offset: pc,
        bytesHex: formatBytesHexUpper(bytes, pos, pos + 4),
        mnemonic,
        operands,
      });
      pos += 4;
    } else {
      const b = bytes[pos];
      out.push({
        offset: baseOffset + pos,
        bytesHex: b.toString(16).toUpperCase().padStart(2, '0'),
        mnemonic: '.byte',
        operands: `0x${b.toString(16).padStart(2, '0')}`,
      });
      pos++;
    }
  }
  return out;
}

/**
 * Disassembles a raw byte slice for `arch` (`'x86_64'`, `'wasm'`, or `'arm64'`) starting at
 * `baseOffset`, returning at most `maxInsns` decoded instructions.
 */
export function disassembleHexSliceWeb(
  bytes: Uint8Array,
  arch: DisasmArchWeb | string,
  baseOffset = 0,
  maxInsns = 256,
): DisasmInstructionWeb[] {
  const cap = Math.max(0, Math.floor(Number(maxInsns) || 0));
  if (!bytes || bytes.length === 0 || cap === 0) return [];
  const safeBase = Math.max(0, Math.floor(Number(baseOffset) || 0));
  const norm = String(arch ?? '').trim().toLowerCase();
  if (norm === 'wasm' || norm === 'wasm32') return disasmWasm(bytes, safeBase, cap);
  if (norm === 'x86_64' || norm === 'x64' || norm === 'amd64') return disasmX8664(bytes, safeBase, cap);
  if (norm === 'arm64' || norm === 'aarch64') return disasmArm64(bytes, safeBase, cap);
  return [];
}

// ============================================================================
// 5. Pure-TS WAV & AIFF Audio Waveform Comparison Engine
// ============================================================================

const DEFAULT_WAVEFORM_BINS = 160;
const MIN_WAVEFORM_BINS = 32;
const MAX_WAVEFORM_BINS = 512;
const SILENCE_DBFS = -120.0;
const MAX_DECODED_MONO_SAMPLES = 32_000_000;
const DIFF_SCORE_THRESHOLD = 0.01;
const MAX_AUDIO_CHUNKS_WALK = 4096;

export interface AudioWaveformMetaWeb {
  path: string;
  format: string;
  sampleRate: number;
  channels: number;
  bitsPerSample: number;
  durationSecs: number;
  peakDbfs: number;
  rmsDbfs: number;
  totalSamples: number;
}

export interface AudioWaveformBinWeb {
  index: number;
  startSec: number;
  endSec: number;
  leftPeak: number;
  rightPeak: number;
  leftRms: number;
  rightRms: number;
  diffScore: number;
}

export interface AudioDiffRegionWeb {
  startSec: number;
  endSec: number;
  peakDelta: number;
}

export interface AudioWaveformCompareResultWeb {
  left: AudioWaveformMetaWeb;
  right: AudioWaveformMetaWeb;
  correlation: number;
  rmsDeltaDb: number;
  identical: boolean;
  bins: AudioWaveformBinWeb[];
  diffRegions: AudioDiffRegionWeb[];
}

export interface DecodedAudioWeb {
  format: string;
  sampleRate: number;
  channels: number;
  bitsPerSample: number;
  samples: Float32Array;
}

function round2(v: number): number {
  if (!Number.isFinite(v)) return 0;
  const r = Math.round(v * 100) / 100;
  return Object.is(r, -0) ? 0 : r;
}

function round4(v: number): number {
  if (!Number.isFinite(v)) return 0;
  const r = Math.round(v * 10_000) / 10_000;
  return Object.is(r, -0) ? 0 : r;
}

function amplitudeToDbfs(amp: number): number {
  if (!Number.isFinite(amp) || amp <= 1e-6) return SILENCE_DBFS;
  return Math.max(SILENCE_DBFS, Math.min(0, 20 * Math.log10(amp)));
}

function matchAscii4(buf: Uint8Array, off: number, s: string): boolean {
  return (
    off + 4 <= buf.length &&
    buf[off] === s.charCodeAt(0) &&
    buf[off + 1] === s.charCodeAt(1) &&
    buf[off + 2] === s.charCodeAt(2) &&
    buf[off + 3] === s.charCodeAt(3)
  );
}

const KSDATAFORMAT_SUBTYPE_PCM = [
  0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
] as const;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = [
  0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
] as const;

function bytesEqualConst(buf: Uint8Array, off: number, target: readonly number[]): boolean {
  if (off + target.length > buf.length) return false;
  for (let i = 0; i < target.length; i++) {
    if (buf[off + i] !== target[i]) return false;
  }
  return true;
}

/**
 * Decodes an 80-bit IEEE 754 extended-precision big-endian float (used by AIFF COMM sampleRate).
 */
export function decodeIeeeExtended80Web(bytes: Uint8Array, offset = 0): number {
  if (offset + 10 > bytes.length) return 0;
  const sign = (bytes[offset] & 0x80) !== 0;
  const exp = ((bytes[offset] & 0x7f) << 8) | bytes[offset + 1];
  let mantissa = 0n;
  for (let i = 2; i < 10; i++) {
    mantissa = (mantissa << 8n) | BigInt(bytes[offset + i]);
  }
  if ((exp === 0 && mantissa === 0n) || exp === 0x7fff) return 0;
  const val = Number(mantissa) * Math.pow(2, exp - 16383 - 63);
  return sign ? -val : val;
}

/**
 * Pure-TS RIFF/WAVE decoder supporting PCM 8/16/24/32-bit, IEEE f32/f64, and WAVE_FORMAT_EXTENSIBLE.
 */
export function decodeWavBytesWeb(raw: Uint8Array, display = 'audio.wav'): DecodedAudioWeb {
  if (raw.length < 12 || !matchAscii4(raw, 0, 'RIFF') || !matchAscii4(raw, 8, 'WAVE')) {
    throw new Error(`不是有效的 WAV 文件头 (${display}) / Invalid WAV header`);
  }

  let fmtTag: number | null = null;
  let channels = 0;
  let sampleRate = 0;
  let bitsPerSample = 0;
  let dataSlice: Uint8Array | null = null;

  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  let pos = 12;
  let chunks = 0;
  while (pos + 8 <= raw.length && chunks < MAX_AUDIO_CHUNKS_WALK) {
    chunks++;
    const idOff = pos;
    const size = view.getUint32(pos + 4, true);
    pos += 8;
    const end = Math.min(raw.length, pos + size);
    const payload = raw.subarray(pos, end);

    if (matchAscii4(raw, idOff, 'fmt ')) {
      if (payload.length < 16) {
        throw new Error(`WAV fmt 块过短 (${display}) / Truncated WAV fmt chunk`);
      }
      const pv = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
      const rawTag = pv.getUint16(0, true);
      channels = pv.getUint16(2, true);
      sampleRate = pv.getUint32(4, true);
      bitsPerSample = pv.getUint16(14, true);
      if (rawTag === 0xfffe && payload.length >= 40) {
        if (bytesEqualConst(payload, 24, KSDATAFORMAT_SUBTYPE_PCM)) fmtTag = 1;
        else if (bytesEqualConst(payload, 24, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)) fmtTag = 3;
        else fmtTag = rawTag;
      } else {
        fmtTag = rawTag;
      }
    } else if (matchAscii4(raw, idOff, 'data')) {
      dataSlice = payload;
    }

    const next = end + (size & 1);
    if (next <= pos && size !== 0) break;
    pos = next;
  }

  if (fmtTag === null) throw new Error(`WAV 文件缺少 fmt 块 (${display})`);
  if (dataSlice === null) throw new Error(`WAV 文件缺少 data 块 (${display})`);
  if (channels === 0 || channels > 64) throw new Error(`WAV 声道数无效 (${channels}, ${display})`);
  if (sampleRate === 0 || sampleRate > 768_000) {
    throw new Error(`WAV 采样率无效 (${sampleRate}, ${display})`);
  }

  let bytesPerSample = 0;
  if (fmtTag === 1 && (bitsPerSample === 8 || bitsPerSample === 16 || bitsPerSample === 24 || bitsPerSample === 32)) {
    bytesPerSample = bitsPerSample / 8;
  } else if (fmtTag === 3 && (bitsPerSample === 32 || bitsPerSample === 64)) {
    bytesPerSample = bitsPerSample / 8;
  } else {
    throw new Error(
      `WAV 暂不支持格式码 0x${fmtTag.toString(16).toUpperCase().padStart(4, '0')} / ${bitsPerSample}-bit (${display})`,
    );
  }

  const frameStride = bytesPerSample * channels;
  const totalFrames = Math.min(Math.floor(dataSlice.length / frameStride), MAX_DECODED_MONO_SAMPLES);
  const samples = new Float32Array(totalFrames);
  const dv = new DataView(dataSlice.buffer, dataSlice.byteOffset, dataSlice.byteLength);
  const invCh = 1 / channels;

  for (let f = 0; f < totalFrames; f++) {
    const base = f * frameStride;
    let sum = 0;
    for (let ch = 0; ch < channels; ch++) {
      const off = base + ch * bytesPerSample;
      let s = 0;
      if (fmtTag === 1 && bitsPerSample === 8) {
        s = (dataSlice[off] - 128) / 128;
      } else if (fmtTag === 1 && bitsPerSample === 16) {
        s = dv.getInt16(off, true) / 32768;
      } else if (fmtTag === 1 && bitsPerSample === 24) {
        let v = dataSlice[off] | (dataSlice[off + 1] << 8) | (dataSlice[off + 2] << 16);
        if (v & 0x800000) v |= 0xff000000;
        s = v / 8388608;
      } else if (fmtTag === 1 && bitsPerSample === 32) {
        s = dv.getInt32(off, true) / 2147483648;
      } else if (fmtTag === 3 && bitsPerSample === 32) {
        const v = dv.getFloat32(off, true);
        s = Number.isFinite(v) ? Math.max(-1, Math.min(1, v)) : 0;
      } else if (fmtTag === 3 && bitsPerSample === 64) {
        const v = dv.getFloat64(off, true);
        s = Number.isFinite(v) ? Math.max(-1, Math.min(1, v)) : 0;
      }
      sum += s;
    }
    const mono = sum * invCh;
    samples[f] = mono < -1 ? -1 : mono > 1 ? 1 : mono;
  }

  return { format: 'WAV', sampleRate, channels, bitsPerSample, samples };
}

/**
 * Pure-TS FORM/AIFF (and uncompressed AIFC) decoder supporting 8/16/24/32-bit signed PCM.
 */
export function decodeAiffBytesWeb(raw: Uint8Array, display = 'audio.aiff'): DecodedAudioWeb {
  if (raw.length < 12 || !matchAscii4(raw, 0, 'FORM')) {
    throw new Error(`不是有效的 AIFF 文件头 (${display}) / Invalid AIFF header`);
  }
  const isAifc = matchAscii4(raw, 8, 'AIFC');
  if (!isAifc && !matchAscii4(raw, 8, 'AIFF')) {
    throw new Error(`不支持的 FORM 容器类型 (${display})`);
  }

  let channels: number | null = null;
  let numSampleFrames = 0;
  let bitsPerSample = 0;
  let sampleRate = 0;
  let littleEndianPcm = false;
  let ssndSlice: Uint8Array | null = null;

  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  let pos = 12;
  let chunks = 0;
  while (pos + 8 <= raw.length && chunks < MAX_AUDIO_CHUNKS_WALK) {
    chunks++;
    const idOff = pos;
    const size = view.getUint32(pos + 4, false);
    pos += 8;
    const end = Math.min(raw.length, pos + size);
    const payload = raw.subarray(pos, end);

    if (matchAscii4(raw, idOff, 'COMM')) {
      if (payload.length < 18) throw new Error(`AIFF COMM 块过短 (${display})`);
      const pv = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
      channels = pv.getUint16(0, false);
      numSampleFrames = pv.getUint32(2, false);
      bitsPerSample = pv.getUint16(6, false);
      const sr = decodeIeeeExtended80Web(payload, 8);
      if (!Number.isFinite(sr) || sr < 1 || sr > 768_000) {
        throw new Error(`AIFF 采样率无效 (${sr}, ${display})`);
      }
      sampleRate = Math.round(sr);
      if (isAifc && payload.length >= 22) {
        if (matchAscii4(payload, 18, 'NONE') || matchAscii4(payload, 18, 'twos')) {
          littleEndianPcm = false;
        } else if (matchAscii4(payload, 18, 'sowt')) {
          littleEndianPcm = true;
        } else {
          throw new Error(`AIFC 暂不支持压缩编码 (${display})`);
        }
      }
    } else if (matchAscii4(raw, idOff, 'SSND')) {
      if (payload.length < 8) throw new Error(`AIFF SSND 块过短 (${display})`);
      const pv = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
      const ssndOffset = pv.getUint32(0, false);
      const dataStart = 8 + ssndOffset;
      if (dataStart > payload.length) throw new Error(`AIFF SSND 偏移越界 (${display})`);
      ssndSlice = payload.subarray(dataStart);
    }

    const next = end + (size & 1);
    if (next <= pos && size !== 0) break;
    pos = next;
  }

  if (channels === null) throw new Error(`AIFF 文件缺少 COMM 块 (${display})`);
  if (channels === 0 || channels > 64) throw new Error(`AIFF 声道数无效 (${channels}, ${display})`);
  if (bitsPerSample !== 8 && bitsPerSample !== 16 && bitsPerSample !== 24 && bitsPerSample !== 32) {
    throw new Error(`AIFF 暂不支持 ${bitsPerSample}-bit PCM (${display})`);
  }

  const bytesPerSample = bitsPerSample / 8;
  const data = ssndSlice ?? new Uint8Array(0);
  const frameStride = bytesPerSample * channels;
  const availFrames = frameStride > 0 ? Math.floor(data.length / frameStride) : 0;
  const declared = numSampleFrames > 0 ? Math.min(numSampleFrames, availFrames) : availFrames;
  const totalFrames = Math.min(declared, MAX_DECODED_MONO_SAMPLES);
  const samples = new Float32Array(totalFrames);
  const dv = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const invCh = 1 / channels;

  for (let f = 0; f < totalFrames; f++) {
    const base = f * frameStride;
    let sum = 0;
    for (let ch = 0; ch < channels; ch++) {
      const off = base + ch * bytesPerSample;
      let s = 0;
      if (bitsPerSample === 8) {
        s = dv.getInt8(off) / 128;
      } else if (bitsPerSample === 16) {
        s = dv.getInt16(off, littleEndianPcm) / 32768;
      } else if (bitsPerSample === 24) {
        let v = littleEndianPcm
          ? data[off] | (data[off + 1] << 8) | (data[off + 2] << 16)
          : (data[off] << 16) | (data[off + 1] << 8) | data[off + 2];
        if (v & 0x800000) v |= 0xff000000;
        s = v / 8388608;
      } else {
        s = dv.getInt32(off, littleEndianPcm) / 2147483648;
      }
      sum += s;
    }
    const mono = sum * invCh;
    samples[f] = mono < -1 ? -1 : mono > 1 ? 1 : mono;
  }

  return {
    format: isAifc ? 'AIFC' : 'AIFF',
    sampleRate,
    channels,
    bitsPerSample,
    samples,
  };
}

function decodeAudioBytesAuto(bytes: Uint8Array, display: string): DecodedAudioWeb {
  if (bytes.length >= 12 && matchAscii4(bytes, 0, 'RIFF') && matchAscii4(bytes, 8, 'WAVE')) {
    return decodeWavBytesWeb(bytes, display);
  }
  if (
    bytes.length >= 12 &&
    matchAscii4(bytes, 0, 'FORM') &&
    (matchAscii4(bytes, 8, 'AIFF') || matchAscii4(bytes, 8, 'AIFC'))
  ) {
    return decodeAiffBytesWeb(bytes, display);
  }
  throw new Error(
    `不支持的音频文件格式 (${display})，离线波形对比内置支持 WAV 与 AIFF / Unsupported audio format (built-in WAV & AIFF)`,
  );
}

function buildWaveformMetaWeb(pathDisplay: string, audio: DecodedAudioWeb): AudioWaveformMetaWeb {
  const totalSamples = audio.samples.length;
  const durationSecs = audio.sampleRate > 0 ? round4(totalSamples / audio.sampleRate) : 0;
  let peak = 0;
  let sumSq = 0;
  for (let i = 0; i < totalSamples; i++) {
    const v = audio.samples[i];
    const a = Math.abs(v);
    if (a > peak) peak = a;
    sumSq += v * v;
  }
  const rms = totalSamples > 0 ? Math.sqrt(sumSq / totalSamples) : 0;
  return {
    path: pathDisplay,
    format: audio.format,
    sampleRate: audio.sampleRate,
    channels: audio.channels,
    bitsPerSample: audio.bitsPerSample,
    durationSecs,
    peakDbfs: round2(amplitudeToDbfs(peak)),
    rmsDbfs: round2(amplitudeToDbfs(rms)),
    totalSamples,
  };
}

function sampleAtTime(samples: Float32Array, sr: number, t: number): number {
  if (samples.length === 0 || sr === 0 || t < 0) return 0;
  const pos = t * sr;
  const idx = Math.floor(pos);
  if (idx >= samples.length) return 0;
  const s0 = samples[idx];
  if (idx + 1 < samples.length) {
    return s0 + (samples[idx + 1] - s0) * (pos - idx);
  }
  return s0;
}

function binEnvelope(
  samples: Float32Array,
  sr: number,
  startSec: number,
  endSec: number,
  isLast: boolean,
): [number, number] {
  if (samples.length === 0 || sr === 0 || endSec <= startSec) return [0, 0];
  const s0 = Math.min(samples.length, Math.floor(startSec * sr));
  let s1 = Math.min(samples.length, Math.ceil(endSec * sr));
  if (isLast && endSec * sr >= samples.length - 0.5) s1 = samples.length;
  if (s0 >= s1) return [0, 0];
  let peak = 0;
  let sumSq = 0;
  for (let i = s0; i < s1; i++) {
    const v = samples[i];
    const a = Math.abs(v);
    if (a > peak) peak = a;
    sumSq += v * v;
  }
  return [peak, Math.sqrt(sumSq / (s1 - s0))];
}

function pearsonNonNegative(xs: number[], ys: number[]): number | null {
  const n = Math.min(xs.length, ys.length);
  if (n < 2) return null;
  let sx = 0;
  let sy = 0;
  for (let i = 0; i < n; i++) {
    sx += xs[i];
    sy += ys[i];
  }
  const mx = sx / n;
  const my = sy / n;
  let cov = 0;
  let vx = 0;
  let vy = 0;
  for (let i = 0; i < n; i++) {
    const dx = xs[i] - mx;
    const dy = ys[i] - my;
    cov += dx * dy;
    vx += dx * dx;
    vy += dy * dy;
  }
  if (vx <= 1e-12 || vy <= 1e-12) return null;
  const denom = Math.sqrt(vx * vy);
  if (denom <= 1e-12) return null;
  return Math.max(0, Math.min(1, cov / denom));
}

export function compareDecodedAudioWeb(
  leftPath: string,
  left: DecodedAudioWeb,
  rightPath: string,
  right: DecodedAudioWeb,
  numBins = DEFAULT_WAVEFORM_BINS,
): AudioWaveformCompareResultWeb {
  const rawBins = Math.floor(Number(numBins) || 0);
  const binsCount =
    rawBins === 0 ? DEFAULT_WAVEFORM_BINS : Math.max(MIN_WAVEFORM_BINS, Math.min(MAX_WAVEFORM_BINS, rawBins));

  const leftMeta = buildWaveformMetaWeb(leftPath, left);
  const rightMeta = buildWaveformMetaWeb(rightPath, right);

  const leftDur = left.sampleRate > 0 ? left.samples.length / left.sampleRate : 0;
  const rightDur = right.sampleRate > 0 ? right.samples.length / right.sampleRate : 0;
  const totalDuration = Math.max(leftDur, rightDur);

  const sameSr = left.sampleRate > 0 && left.sampleRate === right.sampleRate;
  const refSr = Math.max(left.sampleRate, right.sampleRate, 1);
  const totalRefSamples = sameSr
    ? Math.max(left.samples.length, right.samples.length)
    : Math.min(Math.ceil(totalDuration * refSr), MAX_DECODED_MONO_SAMPLES);
  const evalStride = Math.max(1, Math.floor(totalRefSamples / 2_000_000));

  const bins: AudioWaveformBinWeb[] = [];
  const leftRmsEnv: number[] = [];
  const rightRmsEnv: number[] = [];

  let sumL = 0;
  let sumR = 0;
  let sumLL = 0;
  let sumRR = 0;
  let sumLR = 0;
  let corrN = 0;

  for (let i = 0; i < binsCount; i++) {
    const startSec = (totalDuration * i) / binsCount;
    const endSec = (totalDuration * (i + 1)) / binsCount;
    const isLast = i + 1 === binsCount;

    const [leftPeak, leftRms] = binEnvelope(left.samples, left.sampleRate, startSec, endSec, isLast);
    const [rightPeak, rightRms] = binEnvelope(right.samples, right.sampleRate, startSec, endSec, isLast);
    const envDelta = Math.max(Math.abs(leftPeak - rightPeak), Math.abs(leftRms - rightRms));

    let binDiffSq = 0;
    let binEvalN = 0;
    if (totalRefSamples > 0 && endSec > startSec) {
      const k0 = Math.min(totalRefSamples, Math.floor(startSec * refSr));
      const k1 = isLast ? totalRefSamples : Math.min(totalRefSamples, Math.ceil(endSec * refSr));
      for (let k = k0; k < k1; k += evalStride) {
        let lv: number;
        let rv: number;
        if (sameSr) {
          lv = k < left.samples.length ? left.samples[k] : 0;
          rv = k < right.samples.length ? right.samples[k] : 0;
        } else {
          const t = k / refSr;
          lv = sampleAtTime(left.samples, left.sampleRate, t);
          rv = sampleAtTime(right.samples, right.sampleRate, t);
        }
        const d = lv - rv;
        binDiffSq += d * d;
        binEvalN++;
        sumL += lv;
        sumR += rv;
        sumLL += lv * lv;
        sumRR += rv * rv;
        sumLR += lv * rv;
        corrN++;
      }
    }

    const waveRmsDiff = binEvalN > 0 ? Math.sqrt(binDiffSq / binEvalN) : 0;
    const waveDelta = Math.max(0, Math.min(1, waveRmsDiff / Math.SQRT2));
    const diffScore = round4(Math.max(0, Math.min(1, Math.max(envDelta, waveDelta))));

    leftRmsEnv.push(leftRms);
    rightRmsEnv.push(rightRms);
    bins.push({
      index: i,
      startSec: round4(startSec),
      endSec: round4(endSec),
      leftPeak: round4(leftPeak),
      rightPeak: round4(rightPeak),
      leftRms: round4(leftRms),
      rightRms: round4(rightRms),
      diffScore,
    });
  }

  let waveCorr = 1.0;
  if (corrN > 0) {
    const meanL = sumL / corrN;
    const meanR = sumR / corrN;
    const varL = Math.max(0, sumLL / corrN - meanL * meanL);
    const varR = Math.max(0, sumRR / corrN - meanR * meanR);
    if (varL <= 1e-12 && varR <= 1e-12) {
      waveCorr = Math.abs(meanL - meanR) <= 1e-5 ? 1.0 : 0.0;
    } else if (varL <= 1e-12 || varR <= 1e-12) {
      waveCorr = 0.0;
    } else {
      const cov = sumLR / corrN - meanL * meanR;
      const denom = Math.sqrt(varL * varR);
      waveCorr = denom > 1e-12 ? Math.max(0, Math.min(1, cov / denom)) : 0.0;
    }
  }

  const envCorr = pearsonNonNegative(leftRmsEnv, rightRmsEnv);
  const correlation = round4(
    envCorr !== null ? Math.max(0, Math.min(1, Math.min(waveCorr, envCorr))) : Math.max(0, Math.min(1, waveCorr)),
  );
  const rmsDeltaDb = round2(rightMeta.rmsDbfs - leftMeta.rmsDbfs);

  const diffRegions: AudioDiffRegionWeb[] = [];
  let openRegion: AudioDiffRegionWeb | null = null;
  let maxBinDiff = 0;

  for (const bin of bins) {
    if (bin.diffScore > maxBinDiff) maxBinDiff = bin.diffScore;
    if (bin.diffScore > DIFF_SCORE_THRESHOLD) {
      if (openRegion) {
        openRegion.endSec = bin.endSec;
        if (bin.diffScore > openRegion.peakDelta) openRegion.peakDelta = bin.diffScore;
      } else {
        openRegion = { startSec: bin.startSec, endSec: bin.endSec, peakDelta: bin.diffScore };
      }
    } else if (openRegion) {
      diffRegions.push(openRegion);
      openRegion = null;
    }
  }
  if (openRegion) diffRegions.push(openRegion);

  const durationMatch = Math.abs(leftDur - rightDur) <= 1e-3;
  const identical =
    durationMatch &&
    diffRegions.length === 0 &&
    maxBinDiff <= DIFF_SCORE_THRESHOLD &&
    Math.abs(rmsDeltaDb) < 0.05 &&
    correlation >= 0.995;

  return {
    left: leftMeta,
    right: rightMeta,
    correlation,
    rmsDeltaDb,
    identical,
    bins,
    diffRegions,
  };
}

/**
 * Compares two raw WAV/AIFF audio byte buffers' waveforms, loudness envelopes, correlation,
 * and contiguous differing time regions across `numBins` buckets (`0` => 160; clamped `32..=512`).
 */
export function compareAudioWaveformsWeb(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  leftPath = 'left.wav',
  rightPath = 'right.wav',
  numBins = DEFAULT_WAVEFORM_BINS,
): AudioWaveformCompareResultWeb {
  const left = decodeAudioBytesAuto(leftBytes, leftPath);
  const right = decodeAudioBytesAuto(rightBytes, rightPath);
  return compareDecodedAudioWeb(leftPath, left, rightPath, right, numBins);
}
