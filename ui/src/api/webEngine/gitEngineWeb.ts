/**
 * Pure-TypeScript real local `.git/` repository engine for HarmonyOS PC & Web.
 *
 * Reads real authorized `.git/` directories (via HarmonyOS chunked file reads or an
 * in-memory `GitWebFs` map for tests) with zero external `git` CLI dependency:
 * - Resolves `.git` directory / `gitdir:` pointer file / `commondir`
 * - Parses `HEAD`, `refs/heads/*`, `refs/remotes/*`, `refs/tags/*`, `packed-refs`
 * - Parses `.git/index` binary format v2 & v3 (including conflict stage 1/2/3 entries)
 * - Decompresses loose zlib objects via `DecompressionStream('deflate')`
 * - Parses Git packfile v2 (`.idx` v2 fanout + binary search + 64-bit large offsets,
 *   `.pack` v2/v3 with `OBJ_COMMIT`, `OBJ_TREE`, `OBJ_BLOB`, `OBJ_TAG`,
 *   `OBJ_OFS_DELTA`, and `OBJ_REF_DELTA` delta reconstruction)
 */

import type {
  GitChangedFile,
  GitCommitInfo,
  GitCompareResult,
  GitCompareStats,
  GitRepoInfo,
  GitStashInfo,
  TextDiffOptions,
  TextFileDocument,
} from '../types';
import { detectLanguage } from '../../utils/format';
import {
  base64ToBytes,
  decUtf8,
  encUtf8,
  getHarmonyBridge,
  harmonyReadFileChunk,
} from './bridgeDemo';
import { decodeTextWithEncoding, isProbablyBinary } from './encodingBinary';
import {
  compareGitRefsWeb as compareGitRefsDemoWeb,
  inspectGitRepoWeb as inspectGitRepoDemoWeb,
  readGitFileContentWeb as readGitFileContentDemoWeb,
} from './gitDemo';
import { diffTextsWeb } from './textDiffAlgo';

export const GIT_EMPTY_TREE_SHA_WEB = '4b825dc642cb6eb9a060e54bf8d69288fbee4904';

const MAX_GIT_OBJECT_BYTES = 64 * 1024 * 1024; // 64 MiB safety cap
const MAX_GIT_PACK_BYTES = 64 * 1024 * 1024;
const MAX_GIT_INDEX_BYTES = 64 * 1024 * 1024;
const MAX_GIT_INDEX_ENTRIES = 500_000;
const MAX_GIT_DELTA_DEPTH = 32;
const MAX_GIT_TAG_PEEL_DEPTH = 8;
const MAX_GIT_TREE_DEPTH = 64;
const MAX_GIT_TREE_ENTRIES = 50_000;
const MAX_GIT_COMMITS = 40;
const CHUNK_READ_SIZE = 4 * 1024 * 1024;

export interface GitWebDirEntry {
  name: string;
  relPath: string;
  fullPath: string;
  isDir: boolean;
  size: number;
}

export interface GitWebFs {
  readFile(path: string): Promise<Uint8Array | null>;
  listDir(dirPath: string): Promise<GitWebDirEntry[]>;
  exists?(path: string): Promise<boolean>;
}

export type GitWebFsInput =
  | GitWebFs
  | Map<string, Uint8Array | string>
  | Record<string, Uint8Array | string>;

export interface GitIndexEntryWeb {
  path: string;
  sha1: string;
  mode: number;
  fileSize: number;
  stage: number;
}

export interface GitPackIdxV2Web {
  objectCount: number;
  fanout: Uint32Array;
  namesOffset: number;
  offsets32Offset: number;
  largeOffsetsOffset: number;
  raw: Uint8Array;
  sortedOffsets: number[];
}

export type GitObjectTypeWeb = 'commit' | 'tree' | 'blob' | 'tag';

export interface GitObjectWeb {
  type: GitObjectTypeWeb;
  data: Uint8Array;
}

// ---------- Path & Encoding Helpers ----------

function normalizeGitFsPath(raw: string): string {
  const cleaned = raw.trim().replace(/\\/g, '/').replace(/\/+/g, '/');
  if (cleaned.length > 1) {
    return cleaned.replace(/\/+$/, '');
  }
  return cleaned;
}

function joinGitFsPath(base: string, ...parts: string[]): string {
  let acc = normalizeGitFsPath(base);
  for (const part of parts) {
    const clean = part.replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
    if (!clean) continue;
    acc = acc ? (acc === '/' ? `/${clean}` : `${acc}/${clean}`) : clean;
  }
  return acc;
}

function normalizeRelGitPath(relPath: string): string {
  const norm = relPath.trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
  if (!norm) return '';
  for (const seg of norm.split('/')) {
    if (!seg || seg === '.' || seg === '..' || seg.includes('\0')) {
      throw new Error(`无效的相对路径 / Invalid relative Git path: ${relPath}`);
    }
  }
  return norm;
}

function isValidSha1Hex(s: string): boolean {
  return /^[0-9a-fA-F]{40}$/.test(s);
}

function bytesToHex(bytes: Uint8Array, start = 0, end = bytes.length): string {
  let out = '';
  for (let i = start; i < end; i++) {
    out += bytes[i].toString(16).padStart(2, '0');
  }
  return out;
}

function hexToBytes20(hex: string): Uint8Array {
  const out = new Uint8Array(20);
  for (let i = 0; i < 20; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function readU32BE(buf: Uint8Array, off: number): number {
  return (
    ((buf[off] << 24) | (buf[off + 1] << 16) | (buf[off + 2] << 8) | buf[off + 3]) >>> 0
  );
}

function readU16BE(buf: Uint8Array, off: number): number {
  return ((buf[off] << 8) | buf[off + 1]) >>> 0;
}

function readU64BE(buf: Uint8Array, off: number): number {
  const hi = readU32BE(buf, off);
  const lo = readU32BE(buf, off + 4);
  return hi * 0x100000000 + lo;
}

// ---------- FileSystem Adapters (In-Memory Map & HarmonyBridge Chunked Reads) ----------

function isGitWebFs(input: GitWebFsInput): input is GitWebFs {
  return (
    typeof input === 'object' &&
    input !== null &&
    !(input instanceof Map) &&
    typeof (input as GitWebFs).readFile === 'function' &&
    typeof (input as GitWebFs).listDir === 'function'
  );
}

/**
 * Creates an in-memory `GitWebFs` backed by a `Map` or plain object mapping file paths
 * (absolute or relative to `rootPrefix`) to `Uint8Array` or UTF-8 string payloads.
 */
export function createMemoryGitFs(
  files: Map<string, Uint8Array | string> | Record<string, Uint8Array | string>,
  rootPrefix = '',
): GitWebFs {
  const normRoot = rootPrefix ? normalizeGitFsPath(rootPrefix) : '';
  const store = new Map<string, Uint8Array>();

  const put = (rawPath: string, val: Uint8Array | string) => {
    const p = normalizeGitFsPath(rawPath);
    if (!p) return;
    const full =
      normRoot && !p.startsWith(`${normRoot}/`) && p !== normRoot
        ? joinGitFsPath(normRoot, p)
        : p;
    store.set(full, typeof val === 'string' ? encUtf8(val) : val);
  };

  if (files instanceof Map) {
    for (const [k, v] of files.entries()) put(k, v);
  } else {
    for (const k of Object.keys(files)) put(k, files[k]);
  }

  return {
    async readFile(path: string): Promise<Uint8Array | null> {
      const key = normalizeGitFsPath(path);
      return store.get(key) ?? null;
    },
    async exists(path: string): Promise<boolean> {
      const key = normalizeGitFsPath(path);
      if (store.has(key)) return true;
      const prefix = key === '/' ? '/' : `${key}/`;
      for (const k of store.keys()) {
        if (k.startsWith(prefix)) return true;
      }
      return false;
    },
    async listDir(dirPath: string): Promise<GitWebDirEntry[]> {
      const normDir = normalizeGitFsPath(dirPath);
      const prefix = normDir === '/' ? '/' : `${normDir}/`;
      const out: GitWebDirEntry[] = [];
      const seenDirs = new Set<string>();

      for (const [k, bytes] of store.entries()) {
        if (!k.startsWith(prefix)) continue;
        const rel = k.slice(prefix.length);
        if (!rel) continue;
        const parts = rel.split('/');
        // Emit intermediate directories as well as leaf files
        let dirAcc = '';
        for (let i = 0; i < parts.length - 1; i++) {
          dirAcc = dirAcc ? `${dirAcc}/${parts[i]}` : parts[i];
          if (!seenDirs.has(dirAcc)) {
            seenDirs.add(dirAcc);
            out.push({
              name: parts[i],
              relPath: dirAcc,
              fullPath: joinGitFsPath(normDir, dirAcc),
              isDir: true,
              size: 0,
            });
          }
        }
        out.push({
          name: parts[parts.length - 1],
          relPath: rel,
          fullPath: k,
          isDir: false,
          size: bytes.byteLength,
        });
      }
      return out;
    },
  };
}

/**
 * Creates a `GitWebFs` backed by the HarmonyOS native bridge using chunked binary reads
 * (`harmonyReadFileChunk`) with graceful fallback to `readFileBase64`.
 */
export function createHarmonyGitFs(): GitWebFs | null {
  const bridge = getHarmonyBridge();
  if (!bridge) return null;

  return {
    async readFile(path: string): Promise<Uint8Array | null> {
      const target = normalizeGitFsPath(path);
      if (!target) return null;
      if (typeof bridge.readFileChunkBase64 === 'function' || typeof bridge.readFileSliceBase64 === 'function') {
        try {
          const first = await harmonyReadFileChunk(target, 0, CHUNK_READ_SIZE);
          if (!first) return null;
          if (first.fileSize > MAX_GIT_PACK_BYTES) {
            throw new Error(`Git 文件超过安全上限 (64 MB) / Git file exceeds 64 MB safety limit: ${target}`);
          }
          if (first.eof || first.bytesRead >= first.fileSize) {
            return first.bytes;
          }
          const out = new Uint8Array(first.fileSize);
          out.set(first.bytes, 0);
          let offset = first.bytesRead;
          while (offset < first.fileSize) {
            const next = await harmonyReadFileChunk(target, offset, Math.min(CHUNK_READ_SIZE, first.fileSize - offset));
            if (!next || next.bytesRead === 0) break;
            out.set(next.bytes, offset);
            offset += next.bytesRead;
            if (next.eof) break;
          }
          return offset === out.length ? out : out.subarray(0, offset);
        } catch {
          return null;
        }
      }
      try {
        const b64 = await bridge.readFileBase64(target);
        return b64 ? base64ToBytes(b64) : new Uint8Array(0);
      } catch {
        return null;
      }
    },
    async listDir(dirPath: string): Promise<GitWebDirEntry[]> {
      const target = normalizeGitFsPath(dirPath);
      if (!target) return [];
      try {
        const raw = await bridge.listDirectoryJson(target);
        const parsed = JSON.parse(raw || '[]') as
          | Array<{ relPath: string; fullPath?: string; size?: number; isDir?: boolean }>
          | { entries?: Array<{ relPath: string; fullPath?: string; size?: number; isDir?: boolean }> };
        const items = Array.isArray(parsed) ? parsed : Array.isArray(parsed?.entries) ? parsed.entries : [];
        return items
          .filter((it) => it && typeof it.relPath === 'string' && it.relPath.length > 0)
          .map((it) => {
            const rel = it.relPath.replace(/\\/g, '/').replace(/^\/+/, '');
            const name = rel.split('/').pop() || rel;
            return {
              name,
              relPath: rel,
              fullPath: it.fullPath ? normalizeGitFsPath(it.fullPath) : joinGitFsPath(target, rel),
              isDir: Boolean(it.isDir),
              size: Number(it.size) || 0,
            };
          });
      } catch {
        return [];
      }
    },
  };
}

function resolveGitWebFs(repoRoot: string, fsAdapter?: GitWebFsInput): GitWebFs | null {
  if (fsAdapter) {
    return isGitWebFs(fsAdapter) ? fsAdapter : createMemoryGitFs(fsAdapter, repoRoot);
  }
  return createHarmonyGitFs();
}

// ---------- Bounded Zlib Decompression (DecompressionStream('deflate') / raw fallback) ----------

async function runDecompressionStream(
  format: 'deflate' | 'deflate-raw',
  compressed: Uint8Array,
  maxBytes: number,
): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('当前环境缺少流解压支持 / DecompressionStream is unavailable');
  }
  const ds = new DecompressionStream(format);
  const writer = ds.writable.getWriter();
  const reader = ds.readable.getReader();

  const copy = new Uint8Array(compressed.byteLength);
  copy.set(compressed);
  const writePromise = writer.write(copy).then(() => writer.close());
  writePromise.catch(() => {});

  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      if (value) {
        total += value.byteLength;
        if (total > maxBytes) {
          try {
            await reader.cancel();
          } catch {
            // ignore cancel error
          }
          throw new Error('Git 对象解压体积超过安全上限 / Git object decompressed size exceeds safety limit');
        }
        chunks.push(value);
      }
    }
    await writePromise;
  } finally {
    reader.releaseLock();
  }

  const out = new Uint8Array(total);
  let offset = 0;
  for (const ch of chunks) {
    out.set(ch, offset);
    offset += ch.byteLength;
  }
  return out;
}

/**
 * Decompresses an RFC 1950 zlib stream with strict output size bounding.
 * Uses `DecompressionStream('deflate')` with manual RFC 1950 header strip + `deflate-raw` fallback.
 */
export async function inflateZlibBoundedWeb(
  compressed: Uint8Array,
  maxBytes = MAX_GIT_OBJECT_BYTES,
): Promise<Uint8Array> {
  if (compressed.byteLength < 6) {
    throw new Error('损坏的 zlib 数据流 / Truncated zlib stream');
  }
  const cmf = compressed[0];
  const flg = compressed[1];
  if ((cmf & 0x0f) !== 8 || (((cmf << 8) | flg) % 31) !== 0) {
    throw new Error('无效的 zlib 头部 / Invalid RFC 1950 zlib header');
  }
  try {
    return await runDecompressionStream('deflate', compressed, maxBytes);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (msg.includes('safety limit') || msg.includes('安全上限')) {
      throw err;
    }
    const hdrLen = (flg & 0x20) !== 0 ? 6 : 2;
    if (compressed.byteLength <= hdrLen + 4) {
      throw err;
    }
    const rawSlice = compressed.subarray(hdrLen, compressed.byteLength - 4);
    return runDecompressionStream('deflate-raw', rawSlice, maxBytes);
  }
}

// ---------- Git Delta Reconstruction (OBJ_OFS_DELTA / OBJ_REF_DELTA) ----------

function readDeltaVarint(buf: Uint8Array, state: { pos: number }): number {
  let val = 0;
  let shift = 0;
  while (state.pos < buf.length) {
    const b = buf[state.pos++];
    val += (b & 0x7f) * Math.pow(2, shift);
    shift += 7;
    if ((b & 0x80) === 0) {
      return val;
    }
    if (shift > 49) {
      throw new Error('Git delta varint 溢出 / Git delta varint overflow');
    }
  }
  throw new Error('Git delta varint 截断 / Truncated Git delta varint');
}

/**
 * Applies a spec-compliant Git pack delta instruction stream to `base`, returning the
 * reconstructed target object payload with strict bounds verification.
 */
export function applyGitDeltaWeb(base: Uint8Array, delta: Uint8Array): Uint8Array {
  const st = { pos: 0 };
  const srcSize = readDeltaVarint(delta, st);
  if (srcSize !== base.byteLength) {
    throw new Error(
      `Git delta 源对象长度不匹配 (${srcSize} != ${base.byteLength}) / Git delta source size mismatch`,
    );
  }
  const dstSize = readDeltaVarint(delta, st);
  if (dstSize > MAX_GIT_OBJECT_BYTES) {
    throw new Error('Git delta 目标对象超过 64 MiB 安全上限 / Git delta target exceeds 64 MiB limit');
  }

  const out = new Uint8Array(dstSize);
  let outPos = 0;

  while (st.pos < delta.byteLength) {
    const cmd = delta[st.pos++];
    if ((cmd & 0x80) !== 0) {
      // Copy from base
      let cpOff = 0;
      let cpSize = 0;
      if ((cmd & 0x01) !== 0) cpOff |= delta[st.pos++];
      if ((cmd & 0x02) !== 0) cpOff |= delta[st.pos++] << 8;
      if ((cmd & 0x04) !== 0) cpOff |= delta[st.pos++] << 16;
      if ((cmd & 0x08) !== 0) cpOff |= delta[st.pos++] << 24;
      cpOff = cpOff >>> 0;

      if ((cmd & 0x10) !== 0) cpSize |= delta[st.pos++];
      if ((cmd & 0x20) !== 0) cpSize |= delta[st.pos++] << 8;
      if ((cmd & 0x40) !== 0) cpSize |= delta[st.pos++] << 16;
      if (cpSize === 0) cpSize = 0x10000;

      if (st.pos > delta.byteLength) {
        throw new Error('Git delta 复制指令截断 / Truncated Git delta copy instruction');
      }
      if (cpOff + cpSize > base.byteLength || outPos + cpSize > dstSize) {
        throw new Error('Git delta 复制范围越界 / Git delta copy out of bounds');
      }
      out.set(base.subarray(cpOff, cpOff + cpSize), outPos);
      outPos += cpSize;
    } else if (cmd > 0) {
      // Insert literal bytes
      if (st.pos + cmd > delta.byteLength || outPos + cmd > dstSize) {
        throw new Error('Git delta 插入范围越界 / Git delta insert out of bounds');
      }
      out.set(delta.subarray(st.pos, st.pos + cmd), outPos);
      st.pos += cmd;
      outPos += cmd;
    } else {
      throw new Error('Git delta 包含保留指令 0x00 / Invalid Git delta opcode 0x00');
    }
  }

  if (outPos !== dstSize) {
    throw new Error(
      `Git delta 还原长度不匹配 (${outPos} != ${dstSize}) / Git delta output size mismatch`,
    );
  }
  return out;
}

// ---------- Git Pack Index v2 (.idx) Parser & Binary Search ----------

/**
 * Parses a Git Packfile Index v2 (`.idx`) file: validates `\xfftOc` magic + version 2,
 * decodes the 256-entry fanout table, and builds a sorted offset array for exact pack slicing.
 */
export function parseGitPackIdxV2Web(raw: Uint8Array, packByteLength?: number): GitPackIdxV2Web {
  if (
    raw.byteLength < 1032 + 40 ||
    raw[0] !== 0xff ||
    raw[1] !== 0x74 ||
    raw[2] !== 0x4f ||
    raw[3] !== 0x63
  ) {
    throw new Error('无效的 Git pack .idx v2 文件头 / Invalid Git pack .idx v2 magic');
  }
  const version = readU32BE(raw, 4);
  if (version !== 2) {
    throw new Error(`不支持的 Git pack .idx 版本 ${version} / Unsupported Git pack .idx version ${version}`);
  }

  const fanout = new Uint32Array(256);
  let prev = 0;
  for (let i = 0; i < 256; i++) {
    const val = readU32BE(raw, 8 + i * 4);
    if (val < prev) {
      throw new Error('Git pack .idx fanout 表非单调递增 / Non-monotonic fanout table in .idx');
    }
    fanout[i] = val;
    prev = val;
  }

  const objectCount = fanout[255];
  const namesOffset = 1032;
  const crcOffset = namesOffset + objectCount * 20;
  const offsets32Offset = crcOffset + objectCount * 4;
  const largeOffsetsOffset = offsets32Offset + objectCount * 4;
  if (largeOffsetsOffset + 40 > raw.byteLength) {
    throw new Error('Git pack .idx 文件截断 / Truncated Git pack .idx file');
  }

  const offsets: number[] = new Array(objectCount);
  for (let i = 0; i < objectCount; i++) {
    const off32 = readU32BE(raw, offsets32Offset + i * 4);
    if ((off32 & 0x80000000) !== 0) {
      const largeIdx = off32 & 0x7fffffff;
      const largePos = largeOffsetsOffset + largeIdx * 8;
      if (largePos + 8 > raw.byteLength - 40) {
        throw new Error('Git pack .idx 64 位偏移表越界 / Out-of-bounds 64-bit pack offset');
      }
      offsets[i] = readU64BE(raw, largePos);
    } else {
      offsets[i] = off32;
    }
  }
  offsets.sort((a, b) => a - b);
  if (typeof packByteLength === 'number' && packByteLength >= 32) {
    offsets.push(packByteLength - 20);
  }

  return {
    objectCount,
    fanout,
    namesOffset,
    offsets32Offset,
    largeOffsetsOffset,
    raw,
    sortedOffsets: offsets,
  };
}

function compareSha20(buf: Uint8Array, off: number, target: Uint8Array): number {
  for (let i = 0; i < 20; i++) {
    const diff = buf[off + i] - target[i];
    if (diff !== 0) return diff;
  }
  return 0;
}

/**
 * Looks up a 40-char hex SHA-1 inside a parsed `.idx` v2 table via fanout + binary search.
 * Returns the byte offset inside the paired `.pack` file, or `null` if not found.
 */
export function lookupShaInPackIdxV2Web(idx: GitPackIdxV2Web, shaHex: string): number | null {
  if (!isValidSha1Hex(shaHex)) return null;
  const needle = hexToBytes20(shaHex.toLowerCase());
  const firstByte = needle[0];
  let lo = firstByte === 0 ? 0 : idx.fanout[firstByte - 1];
  let hi = idx.fanout[firstByte];

  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const cmp = compareSha20(idx.raw, idx.namesOffset + mid * 20, needle);
    if (cmp === 0) {
      const off32 = readU32BE(idx.raw, idx.offsets32Offset + mid * 4);
      if ((off32 & 0x80000000) !== 0) {
        const largeIdx = off32 & 0x7fffffff;
        return readU64BE(idx.raw, idx.largeOffsetsOffset + largeIdx * 8);
      }
      return off32;
    }
    if (cmp < 0) lo = mid + 1;
    else hi = mid;
  }
  return null;
}

function findNextOffsetInPack(sortedOffsets: number[], currentOffset: number, fallbackEnd: number): number {
  let lo = 0;
  let hi = sortedOffsets.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (sortedOffsets[mid] <= currentOffset) lo = mid + 1;
    else hi = mid;
  }
  return lo < sortedOffsets.length ? sortedOffsets[lo] : fallbackEnd;
}

// ---------- .git/index (v2 / v3) Binary Parser ----------

/**
 * Parses a `.git/index` binary file (version 2 or version 3) into structured entries.
 */
export function parseGitIndexWeb(raw: Uint8Array): GitIndexEntryWeb[] {
  if (
    raw.byteLength < 12 ||
    raw[0] !== 0x44 ||
    raw[1] !== 0x49 ||
    raw[2] !== 0x52 ||
    raw[3] !== 0x43
  ) {
    throw new Error('无效的 .git/index 文件头 / Invalid .git/index signature (expected DIRC)');
  }
  const version = readU32BE(raw, 4);
  if (version !== 2 && version !== 3) {
    throw new Error(`不支持的 .git/index 版本 ${version} / Unsupported .git/index version ${version}`);
  }
  const count = readU32BE(raw, 8);
  if (count > MAX_GIT_INDEX_ENTRIES) {
    throw new Error(`.git/index 条目数 (${count}) 超过安全上限 / .git/index entry count exceeds limit`);
  }

  const entries: GitIndexEntryWeb[] = [];
  let pos = 12;
  for (let i = 0; i < count; i++) {
    const entryStart = pos;
    if (pos + 62 > raw.byteLength) {
      throw new Error('截断的 .git/index 条目 / Truncated .git/index entry');
    }
    const mode = readU32BE(raw, pos + 24);
    const fileSize = readU32BE(raw, pos + 36);
    const sha1 = bytesToHex(raw, pos + 40, pos + 60);
    const flags = readU16BE(raw, pos + 60);
    const stage = (flags >> 12) & 0x03;
    const extended = (flags & 0x4000) !== 0;
    const nameLen = flags & 0x0fff;
    pos += 62;

    if (version >= 3 && extended) {
      if (pos + 2 > raw.byteLength) {
        throw new Error('截断的 .git/index v3 扩展标志 / Truncated .git/index v3 extended flags');
      }
      pos += 2;
    }

    let nameEnd: number;
    if (nameLen < 0x0fff) {
      nameEnd = pos + nameLen;
      if (nameEnd >= raw.byteLength) {
        throw new Error('截断的 .git/index 路径名 / Truncated .git/index entry path');
      }
    } else {
      let nul = pos;
      while (nul < raw.byteLength && raw[nul] !== 0) nul++;
      if (nul >= raw.byteLength) {
        throw new Error('缺少 .git/index 路径终止符 / Missing NUL terminator in .git/index entry');
      }
      nameEnd = nul;
    }

    const entryPath = decUtf8(raw.subarray(pos, nameEnd));
    entries.push({ path: entryPath, sha1, mode, fileSize, stage });

    const unpadded = nameEnd - entryStart;
    const padded = (unpadded + 8) & ~7;
    pos = entryStart + padded;
    if (pos > raw.byteLength) {
      throw new Error('.git/index 条目填充越界 / .git/index entry padding out of bounds');
    }
  }
  return entries;
}

// ---------- Repository Context, Object Store & Packfile Reader ----------

interface LoadedPackPair {
  name: string;
  idx: GitPackIdxV2Web;
  pack: Uint8Array;
}

class RealGitRepoContext {
  readonly worktreeRoot: string;
  readonly gitDir: string;
  readonly commonDir: string;
  readonly fs: GitWebFs;
  private packsLoaded = false;
  private packs: LoadedPackPair[] = [];
  private objectCache = new Map<string, GitObjectWeb>();
  private allRefsCache: Map<string, string> | null = null;

  constructor(worktreeRoot: string, gitDir: string, commonDir: string, fs: GitWebFs) {
    this.worktreeRoot = worktreeRoot;
    this.gitDir = gitDir;
    this.commonDir = commonDir;
    this.fs = fs;
  }

  private async ensurePacksLoaded(): Promise<void> {
    if (this.packsLoaded) return;
    this.packsLoaded = true;
    const packDir = joinGitFsPath(this.commonDir, 'objects', 'pack');
    const entries = await this.fs.listDir(packDir);
    const idxFiles = entries.filter((e) => !e.isDir && e.relPath.endsWith('.idx'));
    for (const idxEntry of idxFiles) {
      const packPath = idxEntry.fullPath.slice(0, -4) + '.pack';
      const [idxBytes, packBytes] = await Promise.all([
        this.fs.readFile(idxEntry.fullPath),
        this.fs.readFile(packPath),
      ]);
      if (!idxBytes || !packBytes || packBytes.byteLength < 32) continue;
      if (
        packBytes[0] !== 0x50 ||
        packBytes[1] !== 0x41 ||
        packBytes[2] !== 0x43 ||
        packBytes[3] !== 0x4b
      ) {
        continue;
      }
      const packVer = readU32BE(packBytes, 4);
      if (packVer !== 2 && packVer !== 3) continue;
      try {
        const idx = parseGitPackIdxV2Web(idxBytes, packBytes.byteLength);
        this.packs.push({ name: idxEntry.name, idx, pack: packBytes });
      } catch {
        // skip corrupted pack index
      }
    }
  }

  private async readPackObjectAtOffset(
    pair: LoadedPackPair,
    entryOffset: number,
    depth: number,
  ): Promise<GitObjectWeb> {
    if (depth > MAX_GIT_DELTA_DEPTH) {
      throw new Error('Git pack delta 递归深度超过上限 (32) / Git pack delta recursion limit exceeded');
    }
    const { pack, idx } = pair;
    const packEnd = pack.byteLength - 20;
    if (entryOffset < 12 || entryOffset >= packEnd) {
      throw new Error(`Git pack 对象偏移越界 (${entryOffset}) / Pack object offset out of bounds`);
    }

    let pos = entryOffset;
    let b = pack[pos++];
    const typeNum = (b >> 4) & 0x07;
    let expectedSize = b & 0x0f;
    let shift = 4;
    while ((b & 0x80) !== 0) {
      if (pos >= packEnd) {
        throw new Error('Git pack 对象头截断 / Truncated pack object header');
      }
      b = pack[pos++];
      expectedSize += (b & 0x7f) * Math.pow(2, shift);
      shift += 7;
    }
    if (expectedSize > MAX_GIT_OBJECT_BYTES) {
      throw new Error('Git pack 对象超过 64 MiB 安全上限 / Pack object exceeds 64 MiB limit');
    }

    const nextOff = findNextOffsetInPack(idx.sortedOffsets, entryOffset, packEnd);

    if (typeNum >= 1 && typeNum <= 4) {
      const typeMap: Record<number, GitObjectTypeWeb> = {
        1: 'commit',
        2: 'tree',
        3: 'blob',
        4: 'tag',
      };
      const compressedSlice = pack.subarray(pos, nextOff);
      const data = await inflateZlibBoundedWeb(compressedSlice, MAX_GIT_OBJECT_BYTES);
      if (data.byteLength !== expectedSize) {
        throw new Error(
          `Git pack 对象解压大小不匹配 (${data.byteLength} != ${expectedSize}) / Pack object size mismatch`,
        );
      }
      return { type: typeMap[typeNum], data };
    }

    if (typeNum === 6) {
      // OBJ_OFS_DELTA
      let c = pack[pos++];
      let negOffset = c & 0x7f;
      while ((c & 0x80) !== 0) {
        if (pos >= packEnd) {
          throw new Error('Git pack OFS_DELTA 偏移截断 / Truncated OFS_DELTA offset');
        }
        c = pack[pos++];
        negOffset = (negOffset + 1) * 128 + (c & 0x7f);
      }
      const baseOffset = entryOffset - negOffset;
      if (baseOffset < 12 || baseOffset >= entryOffset) {
        throw new Error('Git pack OFS_DELTA 基对象偏移无效 / Invalid OFS_DELTA base offset');
      }
      const deltaCompressed = pack.subarray(pos, nextOff);
      const deltaBytes = await inflateZlibBoundedWeb(deltaCompressed, MAX_GIT_OBJECT_BYTES);
      const baseObj = await this.readPackObjectAtOffset(pair, baseOffset, depth + 1);
      const reconstructed = applyGitDeltaWeb(baseObj.data, deltaBytes);
      return { type: baseObj.type, data: reconstructed };
    }

    if (typeNum === 7) {
      // OBJ_REF_DELTA
      if (pos + 20 > nextOff) {
        throw new Error('Git pack REF_DELTA 基对象哈希截断 / Truncated REF_DELTA base SHA');
      }
      const baseSha = bytesToHex(pack, pos, pos + 20);
      pos += 20;
      const deltaCompressed = pack.subarray(pos, nextOff);
      const deltaBytes = await inflateZlibBoundedWeb(deltaCompressed, MAX_GIT_OBJECT_BYTES);
      const baseObj = await this.readObject(baseSha, depth + 1);
      const reconstructed = applyGitDeltaWeb(baseObj.data, deltaBytes);
      return { type: baseObj.type, data: reconstructed };
    }

    throw new Error(`未知的 Git pack 对象类型 ${typeNum} / Unknown Git pack object type ${typeNum}`);
  }

  async readObject(sha: string, depth = 0): Promise<GitObjectWeb> {
    const clean = sha.trim().toLowerCase();
    if (!isValidSha1Hex(clean)) {
      throw new Error(`非法的 Git 对象哈希 / Invalid Git object SHA: ${sha}`);
    }
    const cached = this.objectCache.get(clean);
    if (cached) return cached;

    // 1. Try loose object `.git/objects/xx/yyyy...`
    const loosePath = joinGitFsPath(this.commonDir, 'objects', clean.slice(0, 2), clean.slice(2));
    const looseRaw = await this.fs.readFile(loosePath);
    if (looseRaw && looseRaw.byteLength > 0) {
      const inflated = await inflateZlibBoundedWeb(looseRaw, MAX_GIT_OBJECT_BYTES + 1024);
      const nulIdx = inflated.indexOf(0);
      if (nulIdx < 0) {
        throw new Error(`损坏的松散 Git 对象头 / Malformed loose Git object header: ${clean}`);
      }
      const hdr = decUtf8(inflated.subarray(0, nulIdx));
      const spIdx = hdr.indexOf(' ');
      if (spIdx < 0) {
        throw new Error(`损坏的松散 Git 对象头 / Malformed loose Git object header: ${clean}`);
      }
      const typeStr = hdr.slice(0, spIdx) as GitObjectTypeWeb;
      const expectedSize = Number(hdr.slice(spIdx + 1));
      const body = inflated.subarray(nulIdx + 1);
      if (!Number.isFinite(expectedSize) || body.byteLength !== expectedSize) {
        throw new Error(`Git 对象长度校验失败 / Git object size mismatch: ${clean}`);
      }
      const obj: GitObjectWeb = { type: typeStr, data: body };
      if (this.objectCache.size < 2048) this.objectCache.set(clean, obj);
      return obj;
    }

    // 2. Search packfiles (`.git/objects/pack/*.idx` + `.pack`)
    await this.ensurePacksLoaded();
    for (const pair of this.packs) {
      const off = lookupShaInPackIdxV2Web(pair.idx, clean);
      if (off !== null) {
        const obj = await this.readPackObjectAtOffset(pair, off, depth);
        if (this.objectCache.size < 2048) this.objectCache.set(clean, obj);
        return obj;
      }
    }

    throw new Error(`未找到 Git 对象 / Git object not found: ${clean}`);
  }

  async resolveShortShaPrefix(prefix: string): Promise<string | null> {
    const clean = prefix.trim().toLowerCase();
    if (!/^[0-9a-f]{7,39}$/.test(clean)) return null;
    // Check loose objects in objects/<xx>/
    const fanDir = joinGitFsPath(this.commonDir, 'objects', clean.slice(0, 2));
    const looseEntries = await this.fs.listDir(fanDir);
    const rest = clean.slice(2);
    for (const e of looseEntries) {
      if (!e.isDir && e.name.toLowerCase().startsWith(rest)) {
        const full = `${clean.slice(0, 2)}${e.name.toLowerCase()}`;
        if (isValidSha1Hex(full)) return full;
      }
    }
    // Check packfiles
    await this.ensurePacksLoaded();
    const firstByte = parseInt(clean.slice(0, 2), 16);
    for (const pair of this.packs) {
      const lo = firstByte === 0 ? 0 : pair.idx.fanout[firstByte - 1];
      const hi = pair.idx.fanout[firstByte];
      for (let i = lo; i < hi; i++) {
        const hex = bytesToHex(pair.idx.raw, pair.idx.namesOffset + i * 20, pair.idx.namesOffset + i * 20 + 20);
        if (hex.startsWith(clean)) return hex;
      }
    }
    return null;
  }

  async collectAllRefs(): Promise<Map<string, string>> {
    if (this.allRefsCache) return this.allRefsCache;
    const refs = new Map<string, string>();

    // 1. Parse packed-refs first so loose refs override them
    const packedBytes = await this.fs.readFile(joinGitFsPath(this.commonDir, 'packed-refs'));
    if (packedBytes) {
      const text = decUtf8(packedBytes);
      for (const rawLine of text.split(/\r?\n/)) {
        const line = rawLine.trim();
        if (!line || line.startsWith('#') || line.startsWith('^')) continue;
        const parts = line.split(/\s+/);
        if (parts.length >= 2 && isValidSha1Hex(parts[0])) {
          refs.set(parts[1], parts[0].toLowerCase());
        }
      }
    }

    // 2. Scan loose refs under refs/heads, refs/remotes, refs/tags
    for (const sub of ['heads', 'remotes', 'tags']) {
      const dir = joinGitFsPath(this.commonDir, 'refs', sub);
      const entries = await this.fs.listDir(dir);
      for (const entry of entries) {
        if (entry.isDir) continue;
        const raw = await this.fs.readFile(entry.fullPath);
        if (!raw) continue;
        const first = decUtf8(raw).split(/\r?\n/)[0]?.trim() ?? '';
        const fullRef = `refs/${sub}/${entry.relPath}`;
        if (isValidSha1Hex(first)) {
          refs.set(fullRef, first.toLowerCase());
        } else if (first.startsWith('ref:')) {
          const target = first.slice(4).trim();
          if (target) refs.set(fullRef, `ref:${target}`);
        }
      }
    }

    this.allRefsCache = refs;
    return refs;
  }

  private resolveRefValue(refs: Map<string, string>, name: string): string | null {
    let cur = name;
    for (let i = 0; i < 8; i++) {
      const val = refs.get(cur);
      if (!val) return null;
      if (val.startsWith('ref:')) {
        cur = val.slice(4).trim();
      } else if (isValidSha1Hex(val)) {
        return val;
      } else {
        return null;
      }
    }
    return null;
  }

  async readHead(): Promise<{ currentBranch: string; headSha: string | null }> {
    const refs = await this.collectAllRefs();
    const headBytes = await this.fs.readFile(joinGitFsPath(this.gitDir, 'HEAD'));
    if (!headBytes) return { currentBranch: 'HEAD', headSha: null };
    const first = decUtf8(headBytes).split(/\r?\n/)[0]?.trim() ?? '';
    if (first.startsWith('ref:')) {
      const target = first.slice(4).trim();
      const branch = target.startsWith('refs/heads/') ? target.slice('refs/heads/'.length) : target;
      const sha = this.resolveRefValue(refs, target);
      return { currentBranch: branch || 'HEAD', headSha: sha };
    }
    if (isValidSha1Hex(first)) {
      const lower = first.toLowerCase();
      return { currentBranch: `HEAD (${lower.slice(0, 7)})`, headSha: lower };
    }
    return { currentBranch: 'HEAD', headSha: null };
  }

  async peelToCommit(startSha: string): Promise<{
    treeSha: string;
    firstParent: string | null;
    info: GitCommitInfo;
  }> {
    let cur = startSha.toLowerCase();
    for (let i = 0; i < MAX_GIT_TAG_PEEL_DEPTH; i++) {
      const obj = await this.readObject(cur);
      if (obj.type === 'commit') {
        const parsed = parseCommitObjectWeb(cur, obj.data);
        if (!parsed) {
          throw new Error(`无法解析 Git 提交对象 / Failed to parse commit object: ${cur}`);
        }
        return parsed;
      }
      if (obj.type === 'tag') {
        const text = decUtf8(obj.data);
        const targetLine = text.split(/\r?\n/).find((l) => l.startsWith('object '));
        const next = targetLine?.slice('object '.length).trim() ?? '';
        if (!isValidSha1Hex(next)) {
          throw new Error(`损坏的标签对象 / Malformed tag object: ${cur}`);
        }
        cur = next.toLowerCase();
        continue;
      }
      throw new Error(`Git 对象 ${cur} 类型为 ${obj.type} 而非提交 / Object is ${obj.type}, not a commit`);
    }
    throw new Error('标签嵌套层级过深 / Tag indirection depth exceeded');
  }

  async resolveRefToCommitSha(gitRef: string): Promise<string> {
    let baseRef = gitRef.trim();
    let parentSteps = 0;

    // Support `~N` and repeated `^` parent suffixes
    const tildeMatch = /^(.+?)~(\d+)$/.exec(baseRef);
    if (tildeMatch) {
      baseRef = tildeMatch[1];
      parentSteps += Number(tildeMatch[2]);
    }
    while (baseRef.endsWith('^')) {
      baseRef = baseRef.slice(0, -1);
      parentSteps++;
    }
    if (parentSteps > 64) {
      throw new Error(`无效的 Git 引用 / Invalid Git ref: ${gitRef}`);
    }

    const refs = await this.collectAllRefs();
    let resolved: string | null = null;
    if (baseRef === 'HEAD') {
      resolved = (await this.readHead()).headSha;
    } else if (isValidSha1Hex(baseRef)) {
      resolved = baseRef.toLowerCase();
    } else {
      resolved =
        this.resolveRefValue(refs, baseRef) ??
        this.resolveRefValue(refs, `refs/heads/${baseRef}`) ??
        this.resolveRefValue(refs, `refs/tags/${baseRef}`) ??
        this.resolveRefValue(refs, `refs/remotes/${baseRef}`);
      if (!resolved && /^[0-9a-fA-F]{7,39}$/.test(baseRef)) {
        resolved = await this.resolveShortShaPrefix(baseRef);
      }
    }

    if (!resolved) {
      throw new Error(`无效的 Git 引用 / Invalid Git ref: ${gitRef}`);
    }

    let cur = resolved;
    for (let step = 0; step < parentSteps; step++) {
      const commit = await this.peelToCommit(cur);
      if (!commit.firstParent) {
        throw new Error(`提交没有父提交 / Commit has no parent: ${gitRef}`);
      }
      cur = commit.firstParent;
    }
    return cur;
  }

  async readIndexEntries(): Promise<GitIndexEntryWeb[]> {
    const raw = await this.fs.readFile(joinGitFsPath(this.gitDir, 'index'));
    if (!raw || raw.byteLength === 0 || raw.byteLength > MAX_GIT_INDEX_BYTES) return [];
    try {
      return parseGitIndexWeb(raw);
    } catch {
      return [];
    }
  }

  async collectTreeBlobs(
    treeSha: string,
    prefix = '',
    depth = 0,
    out = new Map<string, string>(),
  ): Promise<Map<string, string>> {
    if (depth > MAX_GIT_TREE_DEPTH || out.size >= MAX_GIT_TREE_ENTRIES) return out;
    const obj = await this.readObject(treeSha);
    if (obj.type !== 'tree') return out;
    const entries = parseTreeEntriesWeb(obj.data);
    for (const entry of entries) {
      if (out.size >= MAX_GIT_TREE_ENTRIES) break;
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.mode === '40000' || entry.mode === '040000') {
        await this.collectTreeBlobs(entry.sha, rel, depth + 1, out);
      } else if (entry.mode !== '160000') {
        out.set(rel, entry.sha);
      }
    }
    return out;
  }

  async findBlobInTree(rootTreeSha: string, relPath: string): Promise<string | null> {
    const segs = relPath.split('/');
    let curTree = rootTreeSha;
    for (let i = 0; i < segs.length; i++) {
      const obj = await this.readObject(curTree);
      if (obj.type !== 'tree') return null;
      const found = parseTreeEntriesWeb(obj.data).find((e) => e.name === segs[i]);
      if (!found) return null;
      const isDir = found.mode === '40000' || found.mode === '040000';
      if (i + 1 === segs.length) {
        return isDir ? null : found.sha;
      }
      if (!isDir) return null;
      curTree = found.sha;
    }
    return null;
  }

  async readStashes(): Promise<GitStashInfo[]> {
    const raw = await this.fs.readFile(joinGitFsPath(this.gitDir, 'logs', 'refs', 'stash'));
    if (!raw) return [];
    const lines = decUtf8(raw)
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    const out: GitStashInfo[] = [];
    // Git reflog stores oldest first, stash@{0} is the newest (last line)
    for (let idx = lines.length - 1, n = 0; idx >= 0; idx--, n++) {
      const line = lines[idx];
      const tabIdx = line.indexOf('\t');
      const subject = tabIdx >= 0 ? line.slice(tabIdx + 1).trim() : '';
      const meta = tabIdx >= 0 ? line.slice(0, tabIdx) : line;
      const tzMatch = /(\d+)\s+([+-]\d{4})\s*$/.exec(meta);
      const date = tzMatch ? formatGitIdentityDateWeb(Number(tzMatch[1]), tzMatch[2]) : '';
      const branchMatch = /(?:WIP on|On)\s+([^:]+):/i.exec(subject);
      out.push({
        reference: `stash@{${n}}`,
        branch: branchMatch ? branchMatch[1].trim() : '',
        subject,
        date,
      });
    }
    return out;
  }
}

// ---------- Commit & Tree Object Parsers ----------

function formatGitIdentityDateWeb(unixSecs: number, tzStr: string): string {
  if (!Number.isFinite(unixSecs)) return '';
  let offsetMinutes = 0;
  const trimmed = tzStr.trim();
  if (/^[+-]\d{4}$/.test(trimmed)) {
    const sign = trimmed[0] === '-' ? -1 : 1;
    const h = Number(trimmed.slice(1, 3));
    const m = Number(trimmed.slice(3, 5));
    if (h <= 23 && m <= 59) {
      offsetMinutes = sign * (h * 60 + m);
    }
  }
  const shifted = new Date((unixSecs + offsetMinutes * 60) * 1000);
  const pad2 = (n: number) => String(n).padStart(2, '0');
  return `${shifted.getUTCFullYear()}-${pad2(shifted.getUTCMonth() + 1)}-${pad2(shifted.getUTCDate())} ${pad2(shifted.getUTCHours())}:${pad2(shifted.getUTCMinutes())}`;
}

function parseAuthorLineWeb(line: string): { author: string; date: string } {
  const trimmed = line.trim();
  const lt = trimmed.indexOf('<');
  if (lt < 0) return { author: trimmed, date: '' };
  const author = trimmed.slice(0, lt).trim();
  const gt = trimmed.indexOf('>', lt);
  if (gt < 0) return { author, date: '' };
  const after = trimmed.slice(gt + 1).trim();
  const parts = after.split(/\s+/);
  const ts = parts[0] ? Number(parts[0]) : NaN;
  const tz = parts[1] || '+0000';
  const date = Number.isFinite(ts) ? formatGitIdentityDateWeb(ts, tz) : '';
  return { author, date };
}

function parseCommitObjectWeb(
  sha: string,
  body: Uint8Array,
): { treeSha: string; firstParent: string | null; info: GitCommitInfo } | null {
  const text = decUtf8(body);
  const splitIdx = text.indexOf('\n\n');
  const headersPart = splitIdx >= 0 ? text.slice(0, splitIdx) : text;
  const msgPart = splitIdx >= 0 ? text.slice(splitIdx + 2) : '';

  let treeSha = '';
  let firstParent: string | null = null;
  let author = '';
  let date = '';

  for (const line of headersPart.split('\n')) {
    if (line.startsWith('tree ')) {
      const t = line.slice(5).trim();
      if (isValidSha1Hex(t)) treeSha = t.toLowerCase();
    } else if (line.startsWith('parent ')) {
      if (!firstParent) {
        const p = line.slice(7).trim();
        if (isValidSha1Hex(p)) firstParent = p.toLowerCase();
      }
    } else if (line.startsWith('author ')) {
      const parsed = parseAuthorLineWeb(line.slice(7));
      author = parsed.author;
      date = parsed.date;
    }
  }
  if (!treeSha) return null;
  const subject = (msgPart.split(/\r?\n/)[0] ?? '').trim();
  return {
    treeSha,
    firstParent,
    info: {
      hash: sha,
      shortHash: sha.slice(0, 7),
      author,
      date,
      subject,
    },
  };
}

interface TreeEntryWeb {
  mode: string;
  name: string;
  sha: string;
}

function parseTreeEntriesWeb(body: Uint8Array): TreeEntryWeb[] {
  const out: TreeEntryWeb[] = [];
  let pos = 0;
  while (pos < body.byteLength) {
    const spaceIdx = body.indexOf(0x20, pos);
    if (spaceIdx < 0) break;
    const mode = decUtf8(body.subarray(pos, spaceIdx));
    const nulIdx = body.indexOf(0x00, spaceIdx + 1);
    if (nulIdx < 0) break;
    const name = decUtf8(body.subarray(spaceIdx + 1, nulIdx));
    const shaStart = nulIdx + 1;
    if (shaStart + 20 > body.byteLength) break;
    out.push({
      mode,
      name,
      sha: bytesToHex(body, shaStart, shaStart + 20),
    });
    pos = shaStart + 20;
  }
  return out;
}

async function openRealGitContext(repoRoot: string, fs: GitWebFs): Promise<RealGitRepoContext> {
  const root = normalizeGitFsPath(repoRoot);
  if (!root) {
    throw new Error('仓库路径不能为空 / Git repository path cannot be empty');
  }
  const dotGitPath = joinGitFsPath(root, '.git');
  let gitDir = dotGitPath;

  // Support `.git` pointer file (`gitdir: ...`) used by submodules & worktrees
  const dotGitBytes = await fs.readFile(dotGitPath);
  if (dotGitBytes && dotGitBytes.byteLength > 0 && dotGitBytes.byteLength <= 16384) {
    const first = decUtf8(dotGitBytes).split(/\r?\n/)[0]?.trim() ?? '';
    if (first.startsWith('gitdir:')) {
      const target = first.slice('gitdir:'.length).trim();
      if (!target) {
        throw new Error('无效的 .git 指针文件 / Invalid .git pointer file');
      }
      gitDir = target.startsWith('/') ? normalizeGitFsPath(target) : joinGitFsPath(root, target);
    }
  }

  // Verify HEAD exists inside gitDir
  const headCheck = await fs.readFile(joinGitFsPath(gitDir, 'HEAD'));
  if (!headCheck) {
    throw new Error(`不是有效的 Git 仓库 / Not a valid Git repository: ${repoRoot}`);
  }

  let commonDir = gitDir;
  const commonDirBytes = await fs.readFile(joinGitFsPath(gitDir, 'commondir'));
  if (commonDirBytes && commonDirBytes.byteLength > 0 && commonDirBytes.byteLength <= 16384) {
    const rel = decUtf8(commonDirBytes).split(/\r?\n/)[0]?.trim() ?? '';
    if (rel) {
      commonDir = rel.startsWith('/') ? normalizeGitFsPath(rel) : joinGitFsPath(gitDir, rel);
    }
  }

  return new RealGitRepoContext(root, gitDir, commonDir, fs);
}

// ---------- Real Async Implementations ----------

async function inspectGitRepoRealWeb(repoRoot: string, fs: GitWebFs): Promise<GitRepoInfo> {
  const ctx = await openRealGitContext(repoRoot, fs);
  const refs = await ctx.collectAllRefs();
  const { currentBranch, headSha } = await ctx.readHead();
  const headShortSha = headSha ? headSha.slice(0, 7) : '';

  const localBranches: string[] = [];
  const remoteBranches: string[] = [];
  const tags: string[] = [];

  for (const key of refs.keys()) {
    if (key.startsWith('refs/heads/')) {
      localBranches.push(key.slice('refs/heads/'.length));
    } else if (key.startsWith('refs/remotes/')) {
      const short = key.slice('refs/remotes/'.length);
      if (!short.endsWith('/HEAD') && short !== 'origin') {
        remoteBranches.push(short);
      }
    } else if (key.startsWith('refs/tags/')) {
      tags.push(key.slice('refs/tags/'.length));
    }
  }
  localBranches.sort();
  remoteBranches.sort();
  tags.sort();

  const commits: GitCommitInfo[] = [];
  const visited = new Set<string>();
  let curSha = headSha;
  while (curSha && commits.length < MAX_GIT_COMMITS && !visited.has(curSha)) {
    visited.add(curSha);
    try {
      const parsed = await ctx.peelToCommit(curSha);
      commits.push(parsed.info);
      curSha = parsed.firstParent;
    } catch {
      break;
    }
  }

  const indexEntries = await ctx.readIndexEntries();
  const conflictFiles: string[] = [];
  const conflictSeen = new Set<string>();
  let isDirty = false;

  for (const entry of indexEntries) {
    if (entry.stage > 0) {
      isDirty = true;
      if (!conflictSeen.has(entry.path)) {
        conflictSeen.add(entry.path);
        conflictFiles.push(entry.path);
      }
      continue;
    }
    if (!isDirty && (entry.mode & 0o170000) === 0o100000) {
      const wtBytes = await ctx.fs.readFile(joinGitFsPath(ctx.worktreeRoot, entry.path));
      if (!wtBytes || wtBytes.byteLength !== entry.fileSize) {
        isDirty = true;
      }
    }
  }

  const stashes = await ctx.readStashes();

  return {
    repoRoot: ctx.worktreeRoot,
    currentBranch,
    headShortSha,
    isDirty,
    localBranches,
    remoteBranches,
    tags,
    commits,
    stashes,
    conflictFiles,
  };
}

interface RefSnapshotFile {
  sha: string | null;
  readBytes: () => Promise<Uint8Array>;
}

async function buildRefSnapshotWeb(
  ctx: RealGitRepoContext,
  gitRef: string,
): Promise<Map<string, RefSnapshotFile>> {
  const ref = gitRef.trim();
  const map = new Map<string, RefSnapshotFile>();
  if (ref === GIT_EMPTY_TREE_SHA_WEB) {
    return map;
  }

  if (ref === 'WORKING_TREE') {
    const entries = await ctx.fs.listDir(ctx.worktreeRoot);
    for (const e of entries) {
      if (e.isDir) continue;
      if (e.relPath === '.git' || e.relPath.startsWith('.git/')) continue;
      map.set(e.relPath, {
        sha: null,
        readBytes: async () => (await ctx.fs.readFile(e.fullPath)) ?? new Uint8Array(0),
      });
    }
    return map;
  }

  if (ref === 'INDEX') {
    const entries = await ctx.readIndexEntries();
    for (const entry of entries) {
      if (entry.stage !== 0) continue;
      const blobSha = entry.sha1;
      map.set(entry.path, {
        sha: blobSha,
        readBytes: async () => (await ctx.readObject(blobSha)).data,
      });
    }
    return map;
  }

  const commitSha = await ctx.resolveRefToCommitSha(ref);
  const commit = await ctx.peelToCommit(commitSha);
  const blobs = await ctx.collectTreeBlobs(commit.treeSha);
  for (const [relPath, blobSha] of blobs.entries()) {
    map.set(relPath, {
      sha: blobSha,
      readBytes: async () => (await ctx.readObject(blobSha)).data,
    });
  }
  return map;
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.byteLength !== b.byteLength) return false;
  for (let i = 0; i < a.byteLength; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function countLinesForStats(text: string): number {
  if (!text) return 0;
  const trimmed = text.endsWith('\n') ? text.slice(0, -1) : text;
  if (!trimmed) return 0;
  return trimmed.split('\n').length;
}

async function compareGitRefsRealWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
  fs: GitWebFs,
): Promise<GitCompareResult> {
  const ctx = await openRealGitContext(repoRoot, fs);
  const [lSnap, rSnap] = await Promise.all([
    buildRefSnapshotWeb(ctx, leftRef),
    buildRefSnapshotWeb(ctx, rightRef),
  ]);

  const allPaths = Array.from(new Set([...lSnap.keys(), ...rSnap.keys()])).sort();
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

  for (const relPath of allPaths) {
    const lItem = lSnap.get(relPath);
    const rItem = rSnap.get(relPath);
    if (lItem && rItem && lItem.sha && rItem.sha && lItem.sha === rItem.sha) {
      continue;
    }

    if (!lItem && rItem) {
      const rBytes = await rItem.readBytes();
      const bin = isProbablyBinary(rBytes);
      const adds = bin ? 0 : countLinesForStats(decodeTextWithEncoding(rBytes).text);
      files.push({
        path: relPath,
        oldPath: null,
        status: 'added',
        additions: adds,
        deletions: 0,
        isBinary: bin,
      });
      stats.added++;
      stats.totalAdditions += adds;
    } else if (lItem && !rItem) {
      const lBytes = await lItem.readBytes();
      const bin = isProbablyBinary(lBytes);
      const dels = bin ? 0 : countLinesForStats(decodeTextWithEncoding(lBytes).text);
      files.push({
        path: relPath,
        oldPath: null,
        status: 'deleted',
        additions: 0,
        deletions: dels,
        isBinary: bin,
      });
      stats.deleted++;
      stats.totalDeletions += dels;
    } else if (lItem && rItem) {
      const [lBytes, rBytes] = await Promise.all([lItem.readBytes(), rItem.readBytes()]);
      if (bytesEqual(lBytes, rBytes)) continue;
      const bin = isProbablyBinary(lBytes) || isProbablyBinary(rBytes);
      if (bin) {
        files.push({
          path: relPath,
          oldPath: null,
          status: 'modified',
          additions: 0,
          deletions: 0,
          isBinary: true,
        });
        stats.modified++;
      } else {
        const lText = decodeTextWithEncoding(lBytes).text;
        const rText = decodeTextWithEncoding(rBytes).text;
        const d = diffTextsWeb(lText, rText, diffOpts);
        const adds = d.stats.changedLines + d.stats.rightOnlyLines;
        const dels = d.stats.changedLines + d.stats.leftOnlyLines;
        files.push({
          path: relPath,
          oldPath: null,
          status: 'modified',
          additions: adds,
          deletions: dels,
          isBinary: false,
        });
        stats.modified++;
        stats.totalAdditions += adds;
        stats.totalDeletions += dels;
      }
    }
  }
  stats.totalFiles = files.length;

  // Walk commits reachable from rightRef stopping at leftRef (when both are real refs)
  const commits: GitCommitInfo[] = [];
  const isVirtual = (r: string) =>
    r === 'WORKING_TREE' || r === 'INDEX' || r === GIT_EMPTY_TREE_SHA_WEB;
  if (!isVirtual(leftRef) && !isVirtual(rightRef) && leftRef.trim() !== rightRef.trim()) {
    try {
      const stopSha = await ctx.resolveRefToCommitSha(leftRef);
      let curSha: string | null = await ctx.resolveRefToCommitSha(rightRef);
      const visited = new Set<string>();
      while (curSha && curSha !== stopSha && commits.length < MAX_GIT_COMMITS && !visited.has(curSha)) {
        visited.add(curSha);
        const parsed = await ctx.peelToCommit(curSha);
        commits.push(parsed.info);
        curSha = parsed.firstParent;
      }
    } catch {
      // ignore range walk errors
    }
  }

  return {
    repoRoot: ctx.worktreeRoot,
    leftRef,
    rightRef,
    files,
    commits,
    stats,
  };
}

async function readGitFileContentRealWeb(
  repoRoot: string,
  gitRef: string,
  relPath: string,
  fs: GitWebFs,
): Promise<TextFileDocument> {
  const ctx = await openRealGitContext(repoRoot, fs);
  const normRel = normalizeRelGitPath(relPath);
  const ref = gitRef.trim();

  let rawBytes: Uint8Array = new Uint8Array(0);
  if (ref === GIT_EMPTY_TREE_SHA_WEB || !normRel) {
    rawBytes = new Uint8Array(0);
  } else if (ref === 'WORKING_TREE') {
    rawBytes = (await ctx.fs.readFile(joinGitFsPath(ctx.worktreeRoot, normRel))) ?? new Uint8Array(0);
  } else if (ref === 'INDEX') {
    const entries = await ctx.readIndexEntries();
    const match = entries.find((e) => e.path === normRel && e.stage === 0);
    if (match) {
      const obj = await ctx.readObject(match.sha1);
      rawBytes = obj.data;
    }
  } else {
    const commitSha = await ctx.resolveRefToCommitSha(ref);
    const commit = await ctx.peelToCommit(commitSha);
    const blobSha = await ctx.findBlobInTree(commit.treeSha, normRel);
    if (blobSha) {
      const obj = await ctx.readObject(blobSha);
      rawBytes = obj.data;
    }
  }

  const bin = isProbablyBinary(rawBytes);
  const fileName = normRel.split('/').pop() || normRel;
  if (bin) {
    return {
      path: `git::${ctx.worktreeRoot}::${ref}::${normRel}`,
      fileName,
      content: '',
      encoding: 'Binary',
      hasBom: false,
      lineEnding: 'LF',
      byteSize: rawBytes.byteLength,
      lineCount: 0,
      language: 'plaintext',
      isBinary: true,
      readOnly: true,
      modifiedMs: Date.now(),
    };
  }

  const decoded = decodeTextWithEncoding(rawBytes);
  const content = decoded.text;
  return {
    path: `git::${ctx.worktreeRoot}::${ref}::${normRel}`,
    fileName,
    content,
    encoding: decoded.encoding,
    hasBom: decoded.hasBom,
    lineEnding: decoded.lineEnding,
    byteSize: rawBytes.byteLength,
    lineCount: content === '' ? 0 : content.split('\n').length,
    language: detectLanguage(normRel),
    isBinary: false,
    readOnly: ref !== 'WORKING_TREE',
    modifiedMs: Date.now(),
  };
}

// ---------- Public Unified Entrypoints (Demo Sync Fallback + Real Local .git Async Engine) ----------

function shouldUseDemoGit(repoRoot: string, fsAdapter?: GitWebFsInput): boolean {
  if (fsAdapter) return false;
  const trimmed = repoRoot.trim();
  if (!trimmed || trimmed.startsWith('demo://')) return true;
  return !getHarmonyBridge();
}

/**
 * Inspects a Git repository: reads real authorized `.git/` directories (loose objects +
 * packfiles + `.git/index` + refs) via HarmonyOS native bridge or an in-memory `GitWebFs`,
 * falling back cleanly to the built-in demo repository for `demo://` preview paths.
 */
export function inspectGitRepoWeb(
  repoRoot: string,
  fsAdapter?: GitWebFsInput,
): GitRepoInfo | Promise<GitRepoInfo> {
  if (shouldUseDemoGit(repoRoot, fsAdapter)) {
    return inspectGitRepoDemoWeb(repoRoot);
  }
  const fs = resolveGitWebFs(repoRoot, fsAdapter);
  if (!fs) {
    return inspectGitRepoDemoWeb(repoRoot);
  }
  return inspectGitRepoRealWeb(repoRoot, fs);
}

/**
 * Compares two Git refs (`HEAD`, branch, tag, SHA, `HEAD~1`, `INDEX`, `WORKING_TREE`)
 * inside a real authorized `.git/` repository or in-memory `GitWebFs`, with `demo://` fallback.
 */
export function compareGitRefsWeb(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
  fsAdapter?: GitWebFsInput,
): GitCompareResult | Promise<GitCompareResult> {
  if (shouldUseDemoGit(repoRoot, fsAdapter)) {
    return compareGitRefsDemoWeb(repoRoot, leftRef, rightRef);
  }
  const fs = resolveGitWebFs(repoRoot, fsAdapter);
  if (!fs) {
    return compareGitRefsDemoWeb(repoRoot, leftRef, rightRef);
  }
  return compareGitRefsRealWeb(repoRoot, leftRef, rightRef, fs);
}

/**
 * Reads a file's content at a specific Git ref (`WORKING_TREE`, `INDEX`, commit, branch, tag)
 * from a real authorized `.git/` repository or in-memory `GitWebFs`, with `demo://` fallback.
 */
export function readGitFileContentWeb(
  repoRoot: string,
  gitRef: string,
  relPath: string,
  fsAdapter?: GitWebFsInput,
): TextFileDocument | Promise<TextFileDocument> {
  if (shouldUseDemoGit(repoRoot, fsAdapter)) {
    return readGitFileContentDemoWeb(repoRoot, gitRef, relPath);
  }
  const fs = resolveGitWebFs(repoRoot, fsAdapter);
  if (!fs) {
    return readGitFileContentDemoWeb(repoRoot, gitRef, relPath);
  }
  return readGitFileContentRealWeb(repoRoot, gitRef, relPath, fs);
}
