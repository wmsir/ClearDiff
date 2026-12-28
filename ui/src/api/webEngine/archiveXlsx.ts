/**
 * Pure-TypeScript offline archive, spreadsheet & snapshot support for HarmonyOS PC & Web:
 * - ZIP64 End-of-Central-Directory Locator & Extra-Field 64-bit offsets/sizes
 * - TAR / TAR.GZ / TGZ (USTAR, GNU LongName, PAX extended headers) listing & extraction
 * - OpenDocument Spreadsheet (.ods) content.xml parser with repeat expansion safety caps
 * - ClearDiff Directory Snapshot (.cdsnap) parser & validator
 */

import { isZipArchivePath, type ZipArchiveIndex, type ZipEntryMeta } from '../zipXlsxWeb';
import { decUtf8, encUtf8, statFileWeb } from './bridgeDemo';
import { readRawBytesWeb } from './encodingBinary';

const MAX_ARCHIVE_ENTRIES = 10_000;
const MAX_ARCHIVE_ENTRY_BYTES = 16 * 1024 * 1024; // 16 MiB per entry
const MAX_ARCHIVE_TOTAL_BYTES = 64 * 1024 * 1024; // 64 MiB cumulative cap per archive
const MAX_SNAPSHOT_BYTES = 64 * 1024 * 1024;
const MAX_SNAPSHOT_ENTRIES = 500_000;
const MAX_ODS_XML_BYTES = 48 * 1024 * 1024;
const MAX_ODS_ROWS = 100_000;
const MAX_ODS_COLS = 512;
const MAX_ODS_ROW_REPEAT_CAP = 10_000;
const MAX_ODS_EMPTY_ROW_GAP = 1_000;

export const SNAPSHOT_FORMAT_WEB = 'cleardiff-folder-snapshot';
export const SNAPSHOT_VERSION_WEB = 1;

// ---------- Path Classifiers ----------

export function isOdsPath(path: string): boolean {
  return /\.ods$/i.test(path.trim());
}

export function isHtmlTablePathWeb(path: string): boolean {
  return /\.(?:html|htm|xhtml)$/i.test(path.trim());
}

export function isTarArchivePath(path: string): boolean {
  const clean = path.trim();
  if (!clean || clean.includes('!/')) return false;
  return /\.(tar|tar\.gz|tgz)$/i.test(clean);
}

export function isGzipTarPath(path: string): boolean {
  const clean = path.trim();
  if (!clean || clean.includes('!/')) return false;
  return /\.(tar\.gz|tgz)$/i.test(clean);
}

export function isSnapshotPathWeb(path: string): boolean {
  const clean = path.trim();
  if (!clean || clean.includes('!/')) return false;
  return /\.cdsnap$/i.test(clean);
}

export function isSupportedArchivePathWeb(path: string): boolean {
  return isZipArchivePath(path) || isTarArchivePath(path);
}

// ---------- Shared Byte / CRC32 / Path Helpers ----------

const CRC32_TABLE = (() => {
  const tbl = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let b = 0; b < 8; b++) {
      c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
    tbl[i] = c >>> 0;
  }
  return tbl;
})();

export function computeCrc32Web(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ bytes[i]) & 0xff];
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function readU16LE(view: DataView, off: number): number {
  return view.getUint16(off, true);
}

function readU32LE(view: DataView, off: number): number {
  return view.getUint32(off, true);
}

function readU64LE(view: DataView, off: number): number {
  const lo = view.getUint32(off, true);
  const hi = view.getUint32(off + 4, true);
  return lo + hi * 0x100000000;
}

function dosDateTimeToMs(dosDate: number, dosTime: number): number {
  const year = ((dosDate >> 9) & 0x7f) + 1980;
  const month = Math.max(1, (dosDate >> 5) & 0x0f) - 1;
  const day = Math.max(1, dosDate & 0x1f);
  const hour = (dosTime >> 11) & 0x1f;
  const minute = (dosTime >> 5) & 0x3f;
  const second = (dosTime & 0x1f) * 2;
  return new Date(year, month, day, hour, minute, second).getTime();
}

export function normalizeArchiveRelPath(raw: string): string | null {
  if (!raw) return null;
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if (code === 0 || code < 0x20 || code === 0x7f) return null;
  }
  let normalized = raw.trim().replace(/\\/g, '/');
  while (normalized.startsWith('./')) normalized = normalized.slice(2);
  normalized = normalized.replace(/^\/+/, '').replace(/\/+$/, '');
  if (!normalized) return null;
  if (/^[a-zA-Z]:/.test(normalized)) return null;
  const segs = normalized.split('/');
  for (const seg of segs) {
    if (!seg || seg === '.' || seg === '..') return null;
  }
  return segs.join('/');
}

function decodeZipEntryName(bytes: Uint8Array, utf8Flag: boolean): string {
  if (utf8Flag) {
    try {
      return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
    } catch {
      // fall through
    }
  } else {
    try {
      return new TextDecoder('gb18030', { fatal: false }).decode(bytes);
    } catch {
      try {
        return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
      } catch {
        // fall through
      }
    }
  }
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
  return out;
}

// ---------- Bounded Stream Decompression (deflate-raw & gzip) ----------

async function decompressBoundedStream(
  format: 'deflate-raw' | 'gzip',
  compressed: Uint8Array,
  maxBytes: number,
): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error(
      `当前运行环境不支持 ${format} 流解压 / Current runtime does not support ${format} stream decompression`,
    );
  }
  const ds = new DecompressionStream(format);
  const writer = ds.writable.getWriter();
  const reader = ds.readable.getReader();

  const copyBuf = new Uint8Array(compressed.byteLength);
  copyBuf.set(compressed);
  const writePromise = writer.write(copyBuf).then(() => writer.close());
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
          const limitMb = Math.round(maxBytes / (1024 * 1024));
          throw new Error(
            `压缩包解压大小超出安全上限 (${limitMb} MB) / Archive decompressed size exceeds safety limit (${limitMb} MB)`,
          );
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
 * Decompresses an RFC 1952 gzip payload with strict output byte capping.
 * Uses `DecompressionStream('gzip')` and falls back to stripping the gzip header + `deflate-raw`.
 */
export async function gunzipBounded(
  compressed: Uint8Array,
  maxBytes = MAX_ARCHIVE_TOTAL_BYTES,
): Promise<Uint8Array> {
  if (compressed.byteLength < 10 || compressed[0] !== 0x1f || compressed[1] !== 0x8b) {
    throw new Error('无效的 GZIP 压缩数据 / Invalid GZIP stream header');
  }
  try {
    return await decompressBoundedStream('gzip', compressed, maxBytes);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (msg.includes('safety limit') || msg.includes('安全上限')) {
      throw err;
    }
    // Manual RFC 1952 header strip + deflate-raw fallback
    if (compressed[2] !== 8) {
      throw new Error('不支持的 GZIP 压缩算法 / Unsupported GZIP compression method');
    }
    const flg = compressed[3];
    let pos = 10;
    if ((flg & 0x04) !== 0) {
      if (pos + 2 > compressed.byteLength) throw new Error('损坏的 GZIP 头 / Truncated GZIP FEXTRA');
      const xlen = compressed[pos] | (compressed[pos + 1] << 8);
      pos += 2 + xlen;
    }
    if ((flg & 0x08) !== 0) {
      while (pos < compressed.byteLength && compressed[pos] !== 0) pos++;
      pos++;
    }
    if ((flg & 0x10) !== 0) {
      while (pos < compressed.byteLength && compressed[pos] !== 0) pos++;
      pos++;
    }
    if ((flg & 0x02) !== 0) {
      pos += 2;
    }
    if (pos >= compressed.byteLength - 8) {
      throw new Error('损坏的 GZIP 流 / Corrupted GZIP stream');
    }
    return decompressBoundedStream('deflate-raw', compressed.subarray(pos, compressed.byteLength - 8), maxBytes);
  }
}

// ---------- ZIP64 Parser & Extractor ----------

export interface Zip64ArchiveIndex extends ZipArchiveIndex {
  isZip64: boolean;
}

/**
 * Parses classic ZIP and ZIP64 archives (End of Central Directory Locator `0x07064b50`,
 * ZIP64 EOCD `0x06064b50`, and per-entry ZIP64 Extended Information Extra Field `0x0001`).
 */
export function parseZip64Index(raw: Uint8Array): Zip64ArchiveIndex {
  const len = raw.byteLength;
  if (len < 22) {
    throw new Error('无效的 ZIP 压缩包（文件过小）/ Invalid ZIP archive');
  }
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);

  // Locate standard End of Central Directory (0x06054b50) within trailing 65,557 bytes
  const minPos = Math.max(0, len - 65557);
  let eocdPos = -1;
  for (let i = len - 22; i >= minPos; i--) {
    if (
      raw[i] === 0x50 &&
      raw[i + 1] === 0x4b &&
      raw[i + 2] === 0x05 &&
      raw[i + 3] === 0x06
    ) {
      const commentLen = readU16LE(view, i + 20);
      if (i + 22 + commentLen <= len) {
        eocdPos = i;
        break;
      }
    }
  }
  if (eocdPos < 0) {
    throw new Error('无效的 ZIP 压缩包（未找到目录尾签名）/ Invalid ZIP archive (EOCD not found)');
  }

  let totalEntries = readU16LE(view, eocdPos + 10);
  let cdSize = readU32LE(view, eocdPos + 12);
  let cdOffset = readU32LE(view, eocdPos + 16);
  let isZip64 = false;

  // Check for ZIP64 End of Central Directory Locator (0x07064b50, 20 bytes directly before EOCD)
  if (eocdPos >= 20) {
    const locPos = eocdPos - 20;
    if (readU32LE(view, locPos) === 0x07064b50) {
      const z64EocdOff = readU64LE(view, locPos + 8);
      if (
        Number.isSafeInteger(z64EocdOff) &&
        z64EocdOff >= 0 &&
        z64EocdOff + 56 <= len &&
        readU32LE(view, z64EocdOff) === 0x06064b50
      ) {
        isZip64 = true;
        const z64Entries = readU64LE(view, z64EocdOff + 32);
        const z64CdSize = readU64LE(view, z64EocdOff + 40);
        const z64CdOffset = readU64LE(view, z64EocdOff + 48);
        if (totalEntries === 0xffff || z64Entries > 0) totalEntries = z64Entries;
        if (cdSize === 0xffffffff || z64CdSize > 0) cdSize = z64CdSize;
        if (cdOffset === 0xffffffff || z64CdOffset > 0) cdOffset = z64CdOffset;
      }
    }
  }

  if (!Number.isSafeInteger(totalEntries) || totalEntries > MAX_ARCHIVE_ENTRIES) {
    throw new Error(
      `压缩包条目数 (${totalEntries}) 超出安全上限 (${MAX_ARCHIVE_ENTRIES}) / Archive entry count (${totalEntries}) exceeds safety limit (${MAX_ARCHIVE_ENTRIES})`,
    );
  }
  if (
    !Number.isSafeInteger(cdOffset) ||
    !Number.isSafeInteger(cdSize) ||
    cdOffset < 0 ||
    cdSize < 0 ||
    cdOffset + cdSize > len
  ) {
    throw new Error('ZIP 中央目录偏移越界 / ZIP central directory out of bounds');
  }

  const entries: ZipEntryMeta[] = [];
  const byPath = new Map<string, ZipEntryMeta>();
  let pos = cdOffset;
  const cdEnd = cdOffset + cdSize;
  let totalUncompressed = 0;

  for (let idx = 0; idx < totalEntries && pos + 46 <= cdEnd; idx++) {
    if (readU32LE(view, pos) !== 0x02014b50) break;

    const flags = readU16LE(view, pos + 8);
    const method = readU16LE(view, pos + 10);
    const dosTime = readU16LE(view, pos + 12);
    const dosDate = readU16LE(view, pos + 14);
    const crc32 = readU32LE(view, pos + 16);
    let compressedSize = readU32LE(view, pos + 20);
    let uncompressedSize = readU32LE(view, pos + 24);
    const nameLen = readU16LE(view, pos + 28);
    const extraLen = readU16LE(view, pos + 30);
    const commentLen = readU16LE(view, pos + 32);
    const diskStart = readU16LE(view, pos + 34);
    let localHeaderOffset = readU32LE(view, pos + 42);

    const nextPos = pos + 46 + nameLen + extraLen + commentLen;
    if (nextPos > len) break;

    // Resolve ZIP64 Extended Information Extra Field (ID 0x0001) when sentinel markers are present
    if (
      uncompressedSize === 0xffffffff ||
      compressedSize === 0xffffffff ||
      localHeaderOffset === 0xffffffff ||
      diskStart === 0xffff
    ) {
      let exPos = pos + 46 + nameLen;
      const exEnd = exPos + extraLen;
      while (exPos + 4 <= exEnd) {
        const headerId = readU16LE(view, exPos);
        const dataSize = readU16LE(view, exPos + 2);
        const fieldStart = exPos + 4;
        const fieldEnd = Math.min(exEnd, fieldStart + dataSize);
        if (headerId === 0x0001) {
          isZip64 = true;
          let cur = fieldStart;
          if (uncompressedSize === 0xffffffff && cur + 8 <= fieldEnd) {
            uncompressedSize = readU64LE(view, cur);
            cur += 8;
          }
          if (compressedSize === 0xffffffff && cur + 8 <= fieldEnd) {
            compressedSize = readU64LE(view, cur);
            cur += 8;
          }
          if (localHeaderOffset === 0xffffffff && cur + 8 <= fieldEnd) {
            localHeaderOffset = readU64LE(view, cur);
            cur += 8;
          }
          break;
        }
        exPos = fieldStart + dataSize;
      }
    }

    const nameBytes = raw.subarray(pos + 46, pos + 46 + nameLen);
    const rawName = decodeZipEntryName(nameBytes, (flags & 0x0800) !== 0);
    const isDir = rawName.endsWith('/') || rawName.endsWith('\\');
    const relPath = normalizeArchiveRelPath(rawName);
    pos = nextPos;

    if (!relPath) continue;
    if (!isDir) {
      totalUncompressed += uncompressedSize;
      if (totalUncompressed > MAX_ARCHIVE_TOTAL_BYTES) {
        const limitMb = Math.round(MAX_ARCHIVE_TOTAL_BYTES / (1024 * 1024));
        throw new Error(
          `压缩包解压总大小超出安全上限 (${limitMb} MB) / Archive total uncompressed size exceeds safety limit (${limitMb} MB)`,
        );
      }
    }

    const meta: ZipEntryMeta = {
      relPath,
      isDir,
      size: isDir ? 0 : uncompressedSize,
      compressedSize,
      crc32,
      modifiedMs: dosDateTimeToMs(dosDate, dosTime),
      method,
      localHeaderOffset,
    };
    entries.push(meta);
    byPath.set(relPath, meta);
  }

  return { raw, entries, byPath, isZip64 };
}

export async function extractZip64Entry(
  index: ZipArchiveIndex,
  relPath: string,
): Promise<Uint8Array> {
  const cleanRel = normalizeArchiveRelPath(relPath);
  if (!cleanRel) throw new Error(`非法压缩包内路径 / Invalid archive entry path: ${relPath}`);
  const meta = index.byPath.get(cleanRel);
  if (!meta) throw new Error(`压缩包内未找到条目 / Archive entry not found: ${cleanRel}`);
  if (meta.isDir) return new Uint8Array();
  if (meta.size > MAX_ARCHIVE_ENTRY_BYTES) {
    const limitMb = Math.round(MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024));
    throw new Error(
      `压缩包条目超过单文件大小上限 (${limitMb} MB) / Archive entry exceeds per-file size limit (${limitMb} MB): ${cleanRel}`,
    );
  }

  const raw = index.raw;
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const off = meta.localHeaderOffset;
  if (off + 30 > raw.byteLength || readU32LE(view, off) !== 0x04034b50) {
    throw new Error(`ZIP 本地文件头损坏 / Corrupted ZIP local file header: ${cleanRel}`);
  }
  const localNameLen = readU16LE(view, off + 26);
  const localExtraLen = readU16LE(view, off + 28);
  const dataStart = off + 30 + localNameLen + localExtraLen;
  const dataEnd = dataStart + meta.compressedSize;
  if (dataEnd > raw.byteLength) {
    throw new Error(`ZIP 数据区越界 / ZIP entry data out of bounds: ${cleanRel}`);
  }
  const payload = raw.subarray(dataStart, dataEnd);

  if (meta.method === 0) {
    return new Uint8Array(payload);
  }
  if (meta.method === 8) {
    return decompressBoundedStream('deflate-raw', payload, MAX_ARCHIVE_ENTRY_BYTES);
  }
  throw new Error(
    `不支持的 ZIP 压缩算法 (method=${meta.method}) / Unsupported ZIP compression method (method=${meta.method}): ${cleanRel}`,
  );
}

// ---------- TAR & TAR.GZ / TGZ Parser & Extractor ----------

export interface TarEntryMeta {
  relPath: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
  dataOffset: number;
  crc32: number | null;
}

export interface TarArchiveIndex {
  tarBytes: Uint8Array;
  entries: TarEntryMeta[];
  byPath: Map<string, TarEntryMeta>;
}

function isZeroTarBlock(buf: Uint8Array, off: number): boolean {
  const end = Math.min(buf.length, off + 512);
  for (let i = off; i < end; i++) {
    if (buf[i] !== 0) return false;
  }
  return true;
}

function parseTarNumber(buf: Uint8Array, off: number, len: number): number {
  if (len <= 0 || off + len > buf.length) return 0;
  // GNU base-256 binary extension (high bit set on first byte)
  if ((buf[off] & 0x80) !== 0) {
    let val = buf[off] & 0x7f;
    for (let i = 1; i < len; i++) {
      val = val * 256 + buf[off + i];
    }
    return val;
  }
  let s = '';
  for (let i = 0; i < len; i++) {
    const b = buf[off + i];
    if (b === 0) break;
    s += String.fromCharCode(b);
  }
  const trimmed = s.trim();
  if (!trimmed) return 0;
  const parsed = Number.parseInt(trimmed, 8);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : 0;
}

function readTarString(buf: Uint8Array, off: number, len: number): string {
  let end = off;
  const max = Math.min(buf.length, off + len);
  while (end < max && buf[end] !== 0) end++;
  return decUtf8(buf.subarray(off, end));
}

function verifyTarChecksum(buf: Uint8Array, off: number): boolean {
  const expected = parseTarNumber(buf, off + 148, 8);
  let unsignedSum = 0;
  let signedSum = 0;
  for (let i = 0; i < 512; i++) {
    const b = i >= 148 && i < 156 ? 0x20 : buf[off + i];
    unsignedSum += b;
    signedSum += b < 128 ? b : b - 256;
  }
  return expected === unsignedSum || expected === signedSum;
}

function parsePaxRecords(payload: Uint8Array): Map<string, string> {
  const text = decUtf8(payload);
  const out = new Map<string, string>();
  let pos = 0;
  while (pos < text.length) {
    const sp = text.indexOf(' ', pos);
    if (sp <= pos) break;
    const recLen = Number.parseInt(text.slice(pos, sp), 10);
    if (!Number.isFinite(recLen) || recLen <= 0 || pos + recLen > text.length) {
      // Fallback line-based scan for non-ASCII byte-length differences
      const nl = text.indexOf('\n', sp + 1);
      if (nl < 0) break;
      const body = text.slice(sp + 1, nl);
      const eq = body.indexOf('=');
      if (eq > 0) out.set(body.slice(0, eq), body.slice(eq + 1));
      pos = nl + 1;
      continue;
    }
    const nl = text.indexOf('\n', sp + 1);
    const bodyEnd = nl >= 0 && nl < pos + recLen ? nl : pos + recLen - 1;
    const body = text.slice(sp + 1, bodyEnd);
    const eq = body.indexOf('=');
    if (eq > 0) out.set(body.slice(0, eq), body.slice(eq + 1));
    pos = nl >= 0 ? nl + 1 : pos + recLen;
  }
  return out;
}

/**
 * Parses a `.tar`, `.tar.gz`, or `.tgz` archive (USTAR / GNU LongName / PAX extended headers)
 * with decompression bomb & path-traversal protection.
 */
export async function parseTarIndex(
  raw: Uint8Array,
  isGzipHint = false,
): Promise<TarArchiveIndex> {
  const isGzip =
    isGzipHint || (raw.byteLength >= 2 && raw[0] === 0x1f && raw[1] === 0x8b);
  const tarBytes = isGzip ? await gunzipBounded(raw, MAX_ARCHIVE_TOTAL_BYTES) : raw;

  if (tarBytes.byteLength < 512) {
    throw new Error('无效的 TAR 归档文件（文件过小）/ Invalid TAR archive');
  }

  const entries: TarEntryMeta[] = [];
  const byPath = new Map<string, TarEntryMeta>();
  let pos = 0;
  let zeroBlocks = 0;
  let totalUncompressed = 0;
  let pendingLongName: string | null = null;
  let pendingPax: Map<string, string> | null = null;
  const globalPax = new Map<string, string>();

  while (pos + 512 <= tarBytes.byteLength) {
    if (isZeroTarBlock(tarBytes, pos)) {
      zeroBlocks++;
      pos += 512;
      if (zeroBlocks >= 2) break;
      continue;
    }
    zeroBlocks = 0;

    if (!verifyTarChecksum(tarBytes, pos)) {
      if (entries.length === 0) {
        throw new Error('无效的 TAR 归档头校验和 / Invalid TAR header checksum');
      }
      break;
    }

    const nameField = readTarString(tarBytes, pos, 100);
    const sizeField = parseTarNumber(tarBytes, pos + 124, 12);
    const mtimeField = parseTarNumber(tarBytes, pos + 136, 12);
    const typeflag = String.fromCharCode(tarBytes[pos + 156]);
    const magic = readTarString(tarBytes, pos + 257, 6);
    const prefix = magic.startsWith('ustar') ? readTarString(tarBytes, pos + 345, 155) : '';

    const dataOffset = pos + 512;
    let size = sizeField;
    let mtimeSecs = mtimeField;

    // Apply PAX overrides for regular/dir entries
    const activePax = pendingPax;
    if (typeflag !== 'x' && typeflag !== 'g') {
      const paxSize = activePax?.get('size') ?? globalPax.get('size');
      if (paxSize !== undefined) {
        const parsedSz = Number.parseInt(paxSize, 10);
        if (Number.isFinite(parsedSz) && parsedSz >= 0) size = parsedSz;
      }
      const paxMtime = activePax?.get('mtime') ?? globalPax.get('mtime');
      if (paxMtime !== undefined) {
        const parsedMt = Number.parseFloat(paxMtime);
        if (Number.isFinite(parsedMt) && parsedMt >= 0) mtimeSecs = parsedMt;
      }
    }

    const paddedSize = Math.ceil(size / 512) * 512;
    const nextPos = dataOffset + paddedSize;
    if (dataOffset + size > tarBytes.byteLength) {
      break;
    }

    if (typeflag === 'L') {
      // GNU LongName for next entry
      const rawLong = tarBytes.subarray(dataOffset, dataOffset + size);
      let end = rawLong.length;
      while (end > 0 && rawLong[end - 1] === 0) end--;
      pendingLongName = decUtf8(rawLong.subarray(0, end));
      pos = nextPos;
      continue;
    }

    if (typeflag === 'x') {
      pendingPax = parsePaxRecords(tarBytes.subarray(dataOffset, dataOffset + size));
      pos = nextPos;
      continue;
    }

    if (typeflag === 'g') {
      const rec = parsePaxRecords(tarBytes.subarray(dataOffset, dataOffset + size));
      for (const [k, v] of rec.entries()) globalPax.set(k, v);
      pos = nextPos;
      continue;
    }

    const rawPath =
      activePax?.get('path') ??
      pendingLongName ??
      (prefix ? `${prefix}/${nameField}` : nameField);
    pendingLongName = null;
    pendingPax = null;

    // Keep regular files ('0', '\0') and directories ('5'); safely skip symlinks/special nodes
    const isDir = typeflag === '5' || rawPath.endsWith('/');
    const isRegular = typeflag === '0' || typeflag === '\0';
    if (!isDir && !isRegular) {
      pos = nextPos;
      continue;
    }

    const relPath = normalizeArchiveRelPath(rawPath);
    if (!relPath) {
      pos = nextPos;
      continue;
    }

    if (entries.length >= MAX_ARCHIVE_ENTRIES) {
      throw new Error(
        `压缩包条目数超出安全上限 (${MAX_ARCHIVE_ENTRIES}) / Archive entry count exceeds safety limit (${MAX_ARCHIVE_ENTRIES})`,
      );
    }
    if (!isDir) {
      totalUncompressed += size;
      if (totalUncompressed > MAX_ARCHIVE_TOTAL_BYTES) {
        const limitMb = Math.round(MAX_ARCHIVE_TOTAL_BYTES / (1024 * 1024));
        throw new Error(
          `压缩包解压总大小超出安全上限 (${limitMb} MB) / Archive total uncompressed size exceeds safety limit (${limitMb} MB)`,
        );
      }
    }

    const entryCrc =
      !isDir && size <= 1024 * 1024
        ? computeCrc32Web(tarBytes.subarray(dataOffset, dataOffset + size))
        : null;
    const meta: TarEntryMeta = {
      relPath,
      isDir,
      size: isDir ? 0 : size,
      modifiedMs: Math.round(mtimeSecs * 1000),
      dataOffset,
      crc32: entryCrc,
    };
    entries.push(meta);
    byPath.set(relPath, meta);
    pos = nextPos;
  }

  return { tarBytes, entries, byPath };
}

export function extractTarEntry(index: TarArchiveIndex, relPath: string): Uint8Array {
  const cleanRel = normalizeArchiveRelPath(relPath);
  if (!cleanRel) throw new Error(`非法归档内路径 / Invalid archive entry path: ${relPath}`);
  const meta = index.byPath.get(cleanRel);
  if (!meta) throw new Error(`归档内未找到条目 / Archive entry not found: ${cleanRel}`);
  if (meta.isDir) return new Uint8Array();
  if (meta.size > MAX_ARCHIVE_ENTRY_BYTES) {
    const limitMb = Math.round(MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024));
    throw new Error(
      `归档条目超过单文件大小上限 (${limitMb} MB) / Archive entry exceeds per-file size limit (${limitMb} MB): ${cleanRel}`,
    );
  }
  return new Uint8Array(index.tarBytes.subarray(meta.dataOffset, meta.dataOffset + meta.size));
}

// ---------- Unified Archive Index Cache (ZIP64 + TAR + TAR.GZ + TGZ) ----------

export interface UnifiedArchiveEntryMeta {
  relPath: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
  crc32: number | null;
}

export interface UnifiedArchiveIndex {
  kind: 'zip' | 'tar';
  entries: UnifiedArchiveEntryMeta[];
  zipIndex?: Zip64ArchiveIndex;
  tarIndex?: TarArchiveIndex;
}

interface ArchiveCacheSlot {
  promise: Promise<UnifiedArchiveIndex>;
  size: number | null;
  checkedAt: number;
}

const ARCHIVE_CACHE = new Map<string, ArchiveCacheSlot>();
const MAX_CACHED_ARCHIVES = 8;
const ARCHIVE_REVALIDATE_MS = 2000;

export async function loadArchiveIndexWeb(archivePath: string): Promise<UnifiedArchiveIndex> {
  const cached = ARCHIVE_CACHE.get(archivePath);
  if (cached) {
    const now = Date.now();
    if (cached.size != null && now - cached.checkedAt > ARCHIVE_REVALIDATE_MS) {
      cached.checkedAt = now;
      const st = await statFileWeb(archivePath);
      if (st && st.size !== cached.size && ARCHIVE_CACHE.get(archivePath) === cached) {
        ARCHIVE_CACHE.delete(archivePath);
        return loadArchiveIndexWeb(archivePath);
      }
    }
    ARCHIVE_CACHE.delete(archivePath);
    ARCHIVE_CACHE.set(archivePath, cached);
    return cached.promise;
  }

  const slot: ArchiveCacheSlot = {
    promise: Promise.resolve(null as unknown as UnifiedArchiveIndex),
    size: null,
    checkedAt: Date.now(),
  };
  slot.promise = (async (): Promise<UnifiedArchiveIndex> => {
    const bytes = await readRawBytesWeb(archivePath);
    slot.size = bytes.byteLength;
    slot.checkedAt = Date.now();
    if (isTarArchivePath(archivePath)) {
      const tarIndex = await parseTarIndex(bytes, isGzipTarPath(archivePath));
      return {
        kind: 'tar',
        entries: tarIndex.entries.map((e) => ({
          relPath: e.relPath,
          isDir: e.isDir,
          size: e.size,
          modifiedMs: e.modifiedMs,
          crc32: e.crc32,
        })),
        tarIndex,
      };
    }
    const zipIndex = parseZip64Index(bytes);
    return {
      kind: 'zip',
      entries: zipIndex.entries.map((e) => ({
        relPath: e.relPath,
        isDir: e.isDir,
        size: e.size,
        modifiedMs: e.modifiedMs,
        crc32: e.isDir ? null : e.crc32,
      })),
      zipIndex,
    };
  })();

  while (ARCHIVE_CACHE.size >= MAX_CACHED_ARCHIVES) {
    const oldest = ARCHIVE_CACHE.keys().next().value;
    if (oldest === undefined) break;
    ARCHIVE_CACHE.delete(oldest);
  }
  ARCHIVE_CACHE.set(archivePath, slot);
  slot.promise.catch(() => {
    if (ARCHIVE_CACHE.get(archivePath) === slot) ARCHIVE_CACHE.delete(archivePath);
  });
  return slot.promise;
}

export async function readArchiveEntryBytesWeb(
  archivePath: string,
  innerRel: string,
): Promise<Uint8Array> {
  const idx = await loadArchiveIndexWeb(archivePath);
  if (idx.kind === 'tar' && idx.tarIndex) {
    return extractTarEntry(idx.tarIndex, innerRel);
  }
  if (idx.zipIndex) {
    return extractZip64Entry(idx.zipIndex, innerRel);
  }
  throw new Error(`无法解析归档 / Unable to read archive: ${archivePath}`);
}

/** Reads bytes from a normal path OR an archive virtual path (`archive.tar.gz!/path/file.txt` / ZIP64). */
export async function readAnyBytesWeb(path: string): Promise<Uint8Array> {
  const bangIdx = path.indexOf('!/');
  if (bangIdx > 0) {
    const archivePath = path.slice(0, bangIdx);
    const innerRel = path.slice(bangIdx + 2);
    if (isSupportedArchivePathWeb(archivePath)) {
      return readArchiveEntryBytesWeb(archivePath, innerRel);
    }
  }
  return readRawBytesWeb(path);
}

// ---------- OpenDocument Spreadsheet (.ods) Parser ----------

export interface ParsedOdsSheet {
  sheetNames: string[];
  activeSheet: string;
  rows: string[][];
  truncated: boolean;
}

function unescapeXmlText(input: string): string {
  if (!input.includes('&')) return input;
  return input.replace(/&(#x[0-9a-fA-F]+|#\d+|amp|lt|gt|quot|apos);/g, (all, ent: string) => {
    if (ent === 'amp') return '&';
    if (ent === 'lt') return '<';
    if (ent === 'gt') return '>';
    if (ent === 'quot') return '"';
    if (ent === 'apos') return "'";
    if (ent.startsWith('#x') || ent.startsWith('#X')) {
      const cp = Number.parseInt(ent.slice(2), 16);
      return Number.isFinite(cp) && cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : all;
    }
    if (ent.startsWith('#')) {
      const cp = Number.parseInt(ent.slice(1), 10);
      return Number.isFinite(cp) && cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : all;
    }
    return all;
  });
}

function findXmlTagEnd(src: string, start: number): number {
  let quote = 0;
  for (let i = start + 1; i < src.length; i++) {
    const ch = src.charCodeAt(i);
    if (quote !== 0) {
      if (ch === quote) quote = 0;
    } else if (ch === 34 || ch === 39) {
      quote = ch;
    } else if (ch === 62 /* '>' */) {
      return i;
    }
  }
  return -1;
}

function getXmlAttr(rawTag: string, attrName: string): string | null {
  // Match either exact prefixed name (e.g. table:name) or local name after whitespace
  let pos = 0;
  // Skip tag name
  while (pos < rawTag.length && !/\s/.test(rawTag[pos])) pos++;
  const localTarget = attrName.includes(':') ? attrName.slice(attrName.indexOf(':') + 1) : attrName;

  while (pos < rawTag.length) {
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length || rawTag[pos] === '/') break;
    const nameStart = pos;
    while (pos < rawTag.length && rawTag[pos] !== '=' && !/\s/.test(rawTag[pos]) && rawTag[pos] !== '/') {
      pos++;
    }
    const name = rawTag.slice(nameStart, pos);
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length || rawTag[pos] !== '=') continue;
    pos++; // skip '='
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length) break;
    const q = rawTag[pos];
    let val = '';
    if (q === '"' || q === "'") {
      pos++;
      const valStart = pos;
      const close = rawTag.indexOf(q, pos);
      if (close < 0) break;
      val = rawTag.slice(valStart, close);
      pos = close + 1;
    } else {
      const valStart = pos;
      while (pos < rawTag.length && !/\s/.test(rawTag[pos]) && rawTag[pos] !== '/') pos++;
      val = rawTag.slice(valStart, pos);
    }
    const colonIdx = name.indexOf(':');
    const localName = colonIdx >= 0 ? name.slice(colonIdx + 1) : name;
    if (name === attrName || localName === localTarget) {
      return unescapeXmlText(val);
    }
  }
  return null;
}

function parseTagHead(rawTag: string): { local: string; closing: boolean; selfClosing: boolean } {
  const trimmed = rawTag.trim();
  const closing = trimmed.startsWith('/');
  const selfClosing = !closing && trimmed.endsWith('/');
  let start = closing ? 1 : 0;
  while (start < trimmed.length && /\s/.test(trimmed[start])) start++;
  let end = start;
  while (end < trimmed.length && !/\s/.test(trimmed[end]) && trimmed[end] !== '/') end++;
  const full = trimmed.slice(start, end);
  const colon = full.indexOf(':');
  return {
    local: colon >= 0 ? full.slice(colon + 1) : full,
    closing,
    selfClosing,
  };
}

function parsePositiveRepeat(val: string | null): number {
  if (!val) return 1;
  const n = Number.parseInt(val.trim(), 10);
  return Number.isFinite(n) && n >= 1 ? n : 1;
}

/**
 * Pure-TS OpenDocument Spreadsheet (`.ods`) parser reading `content.xml`
 * (`table:table`, `table:table-row`, `table:table-cell`, `table:covered-table-cell`)
 * with strict safety caps on `table:number-columns-repeated` and `table:number-rows-repeated`.
 * Works identically in browsers, HarmonyOS desktop, and Node.js without DOMParser.
 */
export async function parseOdsSheet(
  bytes: Uint8Array,
  requestedSheet?: string | null,
): Promise<ParsedOdsSheet> {
  const zip = parseZip64Index(bytes);
  const contentMeta = zip.entries.find((e) => !e.isDir && e.relPath.toLowerCase() === 'content.xml');
  if (!contentMeta) {
    throw new Error('ODS 文件缺少 content.xml / ODS file is missing content.xml');
  }
  const xmlBytes = await extractZip64Entry(zip, contentMeta.relPath);
  if (xmlBytes.byteLength > MAX_ODS_XML_BYTES) {
    throw new Error('ODS content.xml 超出安全大小上限 / ODS content.xml exceeds safety size limit');
  }
  const src = decUtf8(xmlBytes);

  // Pass 1: collect all <table:table> sheet names & exact character spans (supports nested tables cleanly)
  interface SheetSpan {
    name: string;
    start: number;
    end: number;
  }
  const sheets: SheetSpan[] = [];
  {
    let pos = 0;
    let tableDepth = 0;
    let curName = '';
    let curStart = 0;
    while (pos < src.length) {
      const lt = src.indexOf('<', pos);
      if (lt < 0) break;
      if (src.startsWith('<!--', lt)) {
        const end = src.indexOf('-->', lt + 4);
        if (end < 0) break;
        pos = end + 3;
        continue;
      }
      if (src.startsWith('<![CDATA[', lt)) {
        const end = src.indexOf(']]>', lt + 9);
        if (end < 0) break;
        pos = end + 3;
        continue;
      }
      const gt = findXmlTagEnd(src, lt);
      if (gt < 0) break;
      const rawTag = src.slice(lt + 1, gt);
      pos = gt + 1;
      if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
      const head = parseTagHead(rawTag);
      if (head.local === 'table') {
        if (head.closing) {
          if (tableDepth === 1) {
            sheets.push({ name: curName, start: curStart, end: lt });
          }
          tableDepth = Math.max(0, tableDepth - 1);
        } else {
          if (tableDepth === 0) {
            curName = (getXmlAttr(rawTag, 'table:name') || `Sheet${sheets.length + 1}`).trim();
            curStart = pos;
            if (head.selfClosing) {
              sheets.push({ name: curName, start: pos, end: pos });
              continue;
            }
          }
          if (!head.selfClosing) tableDepth++;
        }
      }
    }
  }

  if (sheets.length === 0) {
    throw new Error('未在 ODS 工作簿中找到有效工作表 / No worksheets found in ODS workbook');
  }

  const sheetNames = sheets.map((s) => s.name);
  const chosen =
    (requestedSheet ? sheets.find((s) => s.name === requestedSheet) : null) ?? sheets[0];

  // Pass 2: stream rows & cells inside chosen sheet span
  const rows: string[][] = [];
  let maxCols = 0;
  let truncated = false;
  let pendingEmptyRows = 0;

  let pos = chosen.start;
  const end = chosen.end;
  let inRow = false;
  let rowRepeat = 1;
  let rowVals: string[] = [];
  let pendingEmptyCols = 0;

  let inCell = false;
  let cellRepeat = 1;
  let cellFallbackVal = '';
  let cellParagraphs: string[] = [];
  let inPara = false;
  let paraText = '';

  const finishCell = () => {
    const textVal = cellParagraphs.length > 0 ? cellParagraphs.join('\n') : cellFallbackVal;
    if (textVal === '') {
      if (cellRepeat > MAX_ODS_COLS) {
        pendingEmptyCols += MAX_ODS_COLS;
      } else {
        pendingEmptyCols += cellRepeat;
      }
    } else {
      if (pendingEmptyCols > 0) {
        const room = Math.max(0, MAX_ODS_COLS - rowVals.length);
        const padCount = Math.min(pendingEmptyCols, room);
        for (let k = 0; k < padCount; k++) rowVals.push('');
        if (pendingEmptyCols > room) truncated = true;
        pendingEmptyCols = 0;
      }
      const room = Math.max(0, MAX_ODS_COLS - rowVals.length);
      const emitCount = Math.min(cellRepeat, room);
      if (cellRepeat > room) truncated = true;
      for (let k = 0; k < emitCount; k++) {
        rowVals.push(textVal);
      }
    }
    inCell = false;
    cellRepeat = 1;
    cellFallbackVal = '';
    cellParagraphs = [];
    inPara = false;
    paraText = '';
  };

  const finishRow = () => {
    while (rowVals.length > 0 && rowVals[rowVals.length - 1] === '') {
      rowVals.pop();
    }
    if (rowVals.length === 0) {
      pendingEmptyRows = Math.min(
        MAX_ODS_EMPTY_ROW_GAP + 1,
        pendingEmptyRows + Math.min(rowRepeat, MAX_ODS_EMPTY_ROW_GAP + 1),
      );
    } else {
      if (pendingEmptyRows > 0 && rows.length > 0) {
        const gap = Math.min(pendingEmptyRows, MAX_ODS_EMPTY_ROW_GAP, MAX_ODS_ROWS - rows.length);
        if (pendingEmptyRows > MAX_ODS_EMPTY_ROW_GAP) truncated = true;
        for (let g = 0; g < gap; g++) rows.push([]);
      }
      pendingEmptyRows = 0;
      if (rowVals.length > maxCols) maxCols = rowVals.length;
      const cappedRepeat = Math.min(rowRepeat, MAX_ODS_ROW_REPEAT_CAP, MAX_ODS_ROWS - rows.length);
      if (rowRepeat > MAX_ODS_ROW_REPEAT_CAP || rows.length + cappedRepeat >= MAX_ODS_ROWS && rowRepeat > cappedRepeat) {
        truncated = true;
      }
      for (let r = 0; r < cappedRepeat; r++) {
        rows.push(r === 0 ? rowVals : rowVals.slice());
      }
    }
    inRow = false;
    rowRepeat = 1;
    rowVals = [];
    pendingEmptyCols = 0;
  };

  while (pos < end && rows.length < MAX_ODS_ROWS) {
    const lt = src.indexOf('<', pos);
    if (lt < 0 || lt >= end) {
      if (inPara) {
        paraText += unescapeXmlText(src.slice(pos, end));
      }
      break;
    }
    if (inPara && lt > pos) {
      paraText += unescapeXmlText(src.slice(pos, lt));
    }
    if (src.startsWith('<!--', lt)) {
      const cEnd = src.indexOf('-->', lt + 4);
      if (cEnd < 0 || cEnd >= end) break;
      pos = cEnd + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', lt)) {
      const cEnd = src.indexOf(']]>', lt + 9);
      if (cEnd < 0 || cEnd >= end) break;
      if (inPara) paraText += src.slice(lt + 9, cEnd);
      pos = cEnd + 3;
      continue;
    }
    const gt = findXmlTagEnd(src, lt);
    if (gt < 0 || gt >= end) break;
    const rawTag = src.slice(lt + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const head = parseTagHead(rawTag);

    if (head.local === 'table-row') {
      if (head.closing) {
        if (inCell) finishCell();
        if (inRow) finishRow();
      } else {
        inRow = true;
        rowRepeat = parsePositiveRepeat(getXmlAttr(rawTag, 'table:number-rows-repeated'));
        rowVals = [];
        pendingEmptyCols = 0;
        if (head.selfClosing) {
          finishRow();
        }
      }
      continue;
    }

    if (!inRow) continue;

    if (head.local === 'table-cell' || head.local === 'covered-table-cell') {
      if (head.closing) {
        if (inCell) finishCell();
      } else {
        inCell = true;
        cellRepeat = parsePositiveRepeat(getXmlAttr(rawTag, 'table:number-columns-repeated'));
        cellParagraphs = [];
        inPara = false;
        paraText = '';
        cellFallbackVal =
          getXmlAttr(rawTag, 'office:string-value') ??
          getXmlAttr(rawTag, 'office:value') ??
          getXmlAttr(rawTag, 'office:date-value') ??
          getXmlAttr(rawTag, 'office:time-value') ??
          getXmlAttr(rawTag, 'office:boolean-value') ??
          '';
        if (head.selfClosing) {
          finishCell();
        }
      }
      continue;
    }

    if (!inCell) continue;

    if (head.local === 'p') {
      if (head.closing) {
        if (inPara) {
          cellParagraphs.push(paraText);
          inPara = false;
          paraText = '';
        }
      } else if (head.selfClosing) {
        cellParagraphs.push('');
      } else {
        inPara = true;
        paraText = '';
      }
      continue;
    }

    if (inPara) {
      if (head.local === 's' && !head.closing) {
        const cnt = Math.min(256, parsePositiveRepeat(getXmlAttr(rawTag, 'text:c')));
        paraText += ' '.repeat(cnt);
      } else if (head.local === 'tab' && !head.closing) {
        paraText += '\t';
      } else if (head.local === 'line-break' && !head.closing) {
        paraText += '\n';
      }
    }
  }

  // Pad rectangular grid cleanly
  for (const row of rows) {
    while (row.length < maxCols) row.push('');
  }

  return {
    sheetNames,
    activeSheet: chosen.name,
    rows,
    truncated,
  };
}

// ---------- ClearDiff Directory Snapshot (.cdsnap) Parser ----------

export interface FolderSnapshotEntryWeb {
  relPath: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
  crc32?: number | null;
  sha256?: string | null;
}

export interface FolderSnapshotWeb {
  format: string;
  version: number;
  rootLabel: string;
  createdAt: string;
  includeHashes: boolean;
  entries: FolderSnapshotEntryWeb[];
}

function normalizeSha256Hex(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim().toLowerCase();
  return /^[0-9a-f]{64}$/.test(trimmed) ? trimmed : null;
}

export function parseFolderSnapshotJson(rawText: string): FolderSnapshotWeb {
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawText);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    throw new Error(`快照文件解析失败 / Invalid .cdsnap file: ${msg}`);
  }
  if (!parsed || typeof parsed !== 'object') {
    throw new Error('无效的 ClearDiff 目录快照格式 / Unrecognized ClearDiff snapshot format');
  }
  const obj = parsed as Record<string, unknown>;
  if (obj.format !== SNAPSHOT_FORMAT_WEB) {
    throw new Error('无效的 ClearDiff 目录快照格式 / Unrecognized ClearDiff snapshot format');
  }
  const rawEntries = Array.isArray(obj.entries) ? obj.entries : [];
  const entries: FolderSnapshotEntryWeb[] = [];
  const limit = Math.min(rawEntries.length, MAX_SNAPSHOT_ENTRIES);
  for (let i = 0; i < limit; i++) {
    const item = rawEntries[i];
    if (!item || typeof item !== 'object') continue;
    const rec = item as Record<string, unknown>;
    const rel = typeof rec.relPath === 'string' ? normalizeArchiveRelPath(rec.relPath) : null;
    if (!rel) continue;
    const isDir = Boolean(rec.isDir);
    const size = isDir ? 0 : Math.max(0, Math.floor(Number(rec.size) || 0));
    const modifiedMs = Number.isFinite(Number(rec.modifiedMs)) ? Number(rec.modifiedMs) : 0;
    const crc32 =
      typeof rec.crc32 === 'number' && Number.isFinite(rec.crc32) ? (rec.crc32 >>> 0) : null;
    const sha256 = normalizeSha256Hex(rec.sha256);
    entries.push({
      relPath: rel,
      isDir,
      size,
      modifiedMs,
      ...(crc32 !== null ? { crc32 } : {}),
      ...(sha256 !== null ? { sha256 } : {}),
    });
  }
  return {
    format: SNAPSHOT_FORMAT_WEB,
    version: Number(obj.version) || SNAPSHOT_VERSION_WEB,
    rootLabel: typeof obj.rootLabel === 'string' ? obj.rootLabel : '',
    createdAt: typeof obj.createdAt === 'string' ? obj.createdAt : '',
    includeHashes: Boolean(obj.includeHashes),
    entries,
  };
}

export async function loadFolderSnapshotWeb(path: string): Promise<FolderSnapshotWeb> {
  if (!isSnapshotPathWeb(path)) {
    throw new Error('不是有效的 .cdsnap 快照文件 / Not a .cdsnap snapshot file');
  }
  const st = await statFileWeb(path);
  if (st && st.size > MAX_SNAPSHOT_BYTES) {
    throw new Error('快照文件超过 64 MB 上限 / Snapshot file exceeds 64 MB safety limit');
  }
  const bytes = await readRawBytesWeb(path);
  if (bytes.byteLength > MAX_SNAPSHOT_BYTES) {
    throw new Error('快照文件超过 64 MB 上限 / Snapshot file exceeds 64 MB safety limit');
  }
  return parseFolderSnapshotJson(decUtf8(bytes));
}

// ---------- HTML <table> Multi-Table Parser (B12) ----------

export interface ParsedHtmlTable {
  name: string;
  rows: string[][];
  hasHeaderRow: boolean;
}

export interface ParsedHtmlTablesResult {
  tables: ParsedHtmlTable[];
  sheetNames: string[];
  activeSheet: string;
  rows: string[][];
}

const HTML_NAMED_ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
  ndash: '–',
  mdash: '—',
  copy: '©',
  reg: '®',
  trade: '™',
  hellip: '…',
  bull: '•',
};

function decodeHtmlEntities(input: string): string {
  if (!input.includes('&')) return input;
  return input.replace(/&(#x[0-9a-fA-F]+|#\d+|[a-zA-Z]+);/g, (all, ent: string) => {
    const low = ent.toLowerCase();
    if (low in HTML_NAMED_ENTITIES) return HTML_NAMED_ENTITIES[low];
    if (low.startsWith('#x')) {
      const cp = Number.parseInt(low.slice(2), 16);
      return Number.isFinite(cp) && cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : all;
    }
    if (low.startsWith('#')) {
      const cp = Number.parseInt(low.slice(1), 10);
      return Number.isFinite(cp) && cp >= 0 && cp <= 0x10ffff ? String.fromCodePoint(cp) : all;
    }
    return all;
  });
}

function getHtmlAttrValue(rawTag: string, attrName: string): string | null {
  const target = attrName.toLowerCase();
  let pos = 0;
  while (pos < rawTag.length && !/\s/.test(rawTag[pos])) pos++;
  while (pos < rawTag.length) {
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length || rawTag[pos] === '/') break;
    const nameStart = pos;
    while (pos < rawTag.length && rawTag[pos] !== '=' && !/\s/.test(rawTag[pos]) && rawTag[pos] !== '/') {
      pos++;
    }
    const name = rawTag.slice(nameStart, pos).toLowerCase();
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length || rawTag[pos] !== '=') continue;
    pos++;
    while (pos < rawTag.length && /\s/.test(rawTag[pos])) pos++;
    if (pos >= rawTag.length) break;
    const q = rawTag[pos];
    let val = '';
    if (q === '"' || q === "'") {
      pos++;
      const valStart = pos;
      const close = rawTag.indexOf(q, pos);
      if (close < 0) break;
      val = rawTag.slice(valStart, close);
      pos = close + 1;
    } else {
      const valStart = pos;
      while (pos < rawTag.length && !/\s/.test(rawTag[pos]) && rawTag[pos] !== '/') pos++;
      val = rawTag.slice(valStart, pos);
    }
    if (name === target) return decodeHtmlEntities(val).trim();
  }
  return null;
}

function stripScriptAndStyleBlocks(html: string): string {
  return html
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, '')
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, '')
    .replace(/<!--[\s\S]*?-->/g, '');
}

function htmlFragmentToText(fragment: string): string {
  const withBreaks = fragment
    .replace(/<br\s*\/?>/gi, '\n')
    .replace(/<\/(?:p|div|li)>/gi, '\n');
  const stripped = withBreaks.replace(/<[^>]+>/g, '');
  const decoded = decodeHtmlEntities(stripped);
  return decoded
    .split('\n')
    .map((line) => line.replace(/[ \t\r]+/g, ' ').trim())
    .join('\n')
    .trim();
}

/**
 * Pure-TS multi-table HTML `<table>` parser (B12) extracting every table as a named sheet
 * (`<caption>` > `aria-label` > `id` > `Table N`) with `colspan`/`rowspan` expansion and entity decoding.
 */
export function parseHtmlTablesWeb(
  html: string,
  requestedSheet?: string | null,
): ParsedHtmlTablesResult {
  const MAX_HTML_TABLES = 200;
  const MAX_HTML_ROWS = 50_000;
  const MAX_HTML_COLS = 512;
  const MAX_SPAN = 64;

  const cleaned = stripScriptAndStyleBlocks(html);
  const rawTables: Array<{ attrTag: string; body: string }> = [];

  // Extract top-level <table>...</table> spans safely
  let pos = 0;
  while (pos < cleaned.length && rawTables.length < MAX_HTML_TABLES) {
    const openMatch = /<table\b[^>]*>/i.exec(cleaned.slice(pos));
    if (!openMatch) break;
    const startTagPos = pos + openMatch.index;
    const bodyStart = startTagPos + openMatch[0].length;
    const attrTag = openMatch[0].slice(1, -1);
    let depth = 1;
    let scan = bodyStart;
    let bodyEnd = cleaned.length;
    const tagRe = /<\/?table\b[^>]*>/gi;
    tagRe.lastIndex = bodyStart;
    let m: RegExpExecArray | null;
    while ((m = tagRe.exec(cleaned)) !== null) {
      if (m[0].startsWith('</')) {
        depth--;
        if (depth === 0) {
          bodyEnd = m.index;
          scan = m.index + m[0].length;
          break;
        }
      } else if (!m[0].endsWith('/>')) {
        depth++;
      }
    }
    if (depth > 0) {
      scan = cleaned.length;
    }
    rawTables.push({ attrTag, body: cleaned.slice(bodyStart, bodyEnd) });
    pos = scan;
  }

  const usedNames = new Map<string, number>();
  const uniqueSheetName = (candidate: string): string => {
    const base = candidate.trim() || 'Table';
    const seen = usedNames.get(base) ?? 0;
    usedNames.set(base, seen + 1);
    return seen === 0 ? base : `${base} (${seen + 1})`;
  };

  const tables: ParsedHtmlTable[] = [];

  for (let tIdx = 0; tIdx < rawTables.length; tIdx++) {
    const { attrTag, body } = rawTables[tIdx];
    // Strip nested sub-tables from cell extraction so outer rows stay clean
    const flatBody = body.replace(/<table\b[^>]*>[\s\S]*?<\/table>/gi, '');
    const captionMatch = /<caption\b[^>]*>([\s\S]*?)<\/caption>/i.exec(flatBody);
    const captionText = captionMatch ? htmlFragmentToText(captionMatch[1]) : '';
    const ariaLabel = getHtmlAttrValue(attrTag, 'aria-label') ?? '';
    const idAttr = getHtmlAttrValue(attrTag, 'id') ?? '';
    const name = uniqueSheetName(captionText || ariaLabel || idAttr || `Table ${tIdx + 1}`);

    const grid: string[][] = [];
    const pendingRowSpans = new Map<number, { remaining: number; value: string }>();
    let hasHeaderRow = false;

    const trRe = /<tr\b[^>]*>([\s\S]*?)(?=<\/tr>|<tr\b|$)/gi;
    let trMatch: RegExpExecArray | null;
    let rowIdx = 0;

    while ((trMatch = trRe.exec(flatBody)) !== null && grid.length < MAX_HTML_ROWS) {
      const trInner = trMatch[1];
      const rowCells: string[] = [];
      let col = 0;
      let sawTh = false;
      let sawTd = false;

      const fillSpans = () => {
        while (pendingRowSpans.has(col) && col < MAX_HTML_COLS) {
          const span = pendingRowSpans.get(col)!;
          rowCells.push(span.value);
          if (span.remaining <= 1) pendingRowSpans.delete(col);
          else span.remaining--;
          col++;
        }
      };

      const cellRe = /<(th|td)\b([^>]*)>([\s\S]*?)(?=<\/(?:th|td)>|<(?:th|td)\b|$)/gi;
      let cellMatch: RegExpExecArray | null;
      while ((cellMatch = cellRe.exec(trInner)) !== null && col < MAX_HTML_COLS) {
        fillSpans();
        const tagKind = cellMatch[1].toLowerCase();
        if (tagKind === 'th') sawTh = true;
        else sawTd = true;
        const fakeTag = `${tagKind}${cellMatch[2]}`;
        const rawColSpan = Number.parseInt(getHtmlAttrValue(fakeTag, 'colspan') ?? '1', 10);
        const rawRowSpan = Number.parseInt(getHtmlAttrValue(fakeTag, 'rowspan') ?? '1', 10);
        const colspan = Number.isFinite(rawColSpan) && rawColSpan >= 1 ? Math.min(MAX_SPAN, rawColSpan) : 1;
        const rowspan = Number.isFinite(rawRowSpan) && rawRowSpan >= 1 ? Math.min(MAX_SPAN, rawRowSpan) : 1;
        const val = htmlFragmentToText(cellMatch[3]);

        for (let c = 0; c < colspan && col < MAX_HTML_COLS; c++) {
          rowCells.push(c === 0 ? val : '');
          if (rowspan > 1) {
            pendingRowSpans.set(col, { remaining: rowspan - 1, value: c === 0 ? val : '' });
          }
          col++;
        }
      }
      fillSpans();

      if (rowCells.length > 0) {
        if (rowIdx === 0 && sawTh && !sawTd) hasHeaderRow = true;
        grid.push(rowCells);
        rowIdx++;
      }
    }

    let maxCols = 0;
    for (const r of grid) if (r.length > maxCols) maxCols = r.length;
    for (const r of grid) while (r.length < maxCols) r.push('');

    tables.push({ name, rows: grid, hasHeaderRow });
  }

  const sheetNames = tables.map((t) => t.name);
  const chosen =
    (requestedSheet ? tables.find((t) => t.name === requestedSheet) : null) ?? tables[0] ?? null;

  return {
    tables,
    sheetNames,
    activeSheet: chosen ? chosen.name : '',
    rows: chosen ? chosen.rows : [],
  };
}

// ---------- JSON & ODS Serialization Helpers (B15) ----------

function escapeXmlContent(raw: string): string {
  return raw
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

/**
 * Serializes tabular headers & rows into pretty-printed JSON (`objects` array-of-objects
 * or `arrays` 2D array format).
 */
export function serializeJsonTableWeb(
  headers: string[],
  rows: string[][],
  style: 'objects' | 'arrays' = 'objects',
): string {
  if (style === 'arrays') {
    const out = headers.length > 0 ? [headers, ...rows] : rows;
    return `${JSON.stringify(out, null, 2)}\n`;
  }
  const safeHeaders = headers.map((h, idx) => h.trim() || `col_${idx + 1}`);
  const objs = rows.map((row) => {
    const rec: Record<string, string> = {};
    for (let c = 0; c < safeHeaders.length; c++) {
      rec[safeHeaders[c]] = row[c] ?? '';
    }
    return rec;
  });
  return `${JSON.stringify(objs, null, 2)}\n`;
}

/** Serializes one or more named worksheets into valid OpenDocument `content.xml`. */
export function serializeOdsContentXmlWeb(
  sheets: Array<{ name: string; rows: string[][] }>,
): string {
  const safeSheets = sheets.length > 0 ? sheets : [{ name: 'Sheet1', rows: [] }];
  const tablesXml = safeSheets
    .map((sheet) => {
      const sheetName = escapeXmlContent(sheet.name || 'Sheet1');
      const rowsXml = sheet.rows
        .map((row) => {
          const cellsXml = row
            .map((cellVal) => {
              const v = cellVal ?? '';
              const trimmed = v.trim();
              const isNum = trimmed !== '' && /^-?\d+(?:\.\d+)?$/.test(trimmed) && Number.isFinite(Number(trimmed));
              const paras = v
                .split('\n')
                .map((line) => `<text:p>${escapeXmlContent(line)}</text:p>`)
                .join('');
              if (isNum) {
                return `<table:table-cell office:value-type="float" office:value="${escapeXmlContent(trimmed)}">${paras}</table:table-cell>`;
              }
              return `<table:table-cell office:value-type="string">${paras}</table:table-cell>`;
            })
            .join('');
          return `<table:table-row>${cellsXml}</table:table-row>`;
        })
        .join('');
      return `<table:table table:name="${sheetName}">${rowsXml}</table:table>`;
    })
    .join('');

  return (
    '<?xml version="1.0" encoding="UTF-8"?>\n' +
    '<office:document-content ' +
    'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" ' +
    'xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" ' +
    'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" ' +
    'office:version="1.2">' +
    '<office:body><office:spreadsheet>' +
    tablesXml +
    '</office:spreadsheet></office:body></office:document-content>'
  );
}

function buildStoredZipBytesWeb(entries: Array<{ name: string; data: Uint8Array }>): Uint8Array {
  const localParts: Uint8Array[] = [];
  const cdParts: Uint8Array[] = [];
  let offset = 0;

  for (const entry of entries) {
    const nameBytes = encUtf8(entry.name);
    const data = entry.data;
    const crc = computeCrc32Web(data);

    const lfh = new Uint8Array(30 + nameBytes.length);
    const lv = new DataView(lfh.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true);
    lv.setUint16(6, 0x0800, true);
    lv.setUint16(8, 0, true); // stored
    lv.setUint32(14, crc, true);
    lv.setUint32(18, data.length, true);
    lv.setUint32(22, data.length, true);
    lv.setUint16(26, nameBytes.length, true);
    lv.setUint16(28, 0, true);
    lfh.set(nameBytes, 30);
    localParts.push(lfh, data);

    const cdh = new Uint8Array(46 + nameBytes.length);
    const cv = new DataView(cdh.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 20, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, 0x0800, true);
    cv.setUint16(10, 0, true);
    cv.setUint32(16, crc, true);
    cv.setUint32(20, data.length, true);
    cv.setUint32(24, data.length, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint16(30, 0, true);
    cv.setUint16(32, 0, true);
    cv.setUint32(42, offset, true);
    cdh.set(nameBytes, 46);
    cdParts.push(cdh);

    offset += lfh.length + data.length;
  }

  let cdSize = 0;
  for (const p of cdParts) cdSize += p.length;

  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(8, entries.length, true);
  ev.setUint16(10, entries.length, true);
  ev.setUint32(12, cdSize, true);
  ev.setUint32(16, offset, true);

  const totalLen = offset + cdSize + eocd.length;
  const out = new Uint8Array(totalLen);
  let cur = 0;
  for (const p of localParts) {
    out.set(p, cur);
    cur += p.length;
  }
  for (const p of cdParts) {
    out.set(p, cur);
    cur += p.length;
  }
  out.set(eocd, cur);
  return out;
}

/** Builds a standards-compliant `.ods` OpenDocument Spreadsheet archive as `Uint8Array`. */
export function serializeOdsBytesWeb(
  sheets: Array<{ name: string; rows: string[][] }>,
): Uint8Array {
  const mime = 'application/vnd.oasis.opendocument.spreadsheet';
  const manifestXml =
    '<?xml version="1.0" encoding="UTF-8"?>\n' +
    '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">' +
    `<manifest:file-entry manifest:full-path="/" manifest:media-type="${mime}"/>` +
    '<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>' +
    '<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>' +
    '</manifest:manifest>';
  const stylesXml =
    '<?xml version="1.0" encoding="UTF-8"?>\n' +
    '<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:version="1.2"/>';
  const contentXml = serializeOdsContentXmlWeb(sheets);
  return buildStoredZipBytesWeb([
    { name: 'mimetype', data: encUtf8(mime) },
    { name: 'META-INF/manifest.xml', data: encUtf8(manifestXml) },
    { name: 'styles.xml', data: encUtf8(stylesXml) },
    { name: 'content.xml', data: encUtf8(contentXml) },
  ]);
}

/**
 * Updates a single sheet inside an existing `.ods` workbook while preserving all other sheets,
 * returning new `.ods` archive bytes.
 */
export async function patchOdsSheetBytesWeb(
  originalOdsBytes: Uint8Array,
  targetSheet: string | null,
  updatedRows: string[][],
): Promise<Uint8Array> {
  const first = await parseOdsSheet(originalOdsBytes, targetSheet);
  const sheets: Array<{ name: string; rows: string[][] }> = [];
  for (const sheetName of first.sheetNames) {
    if (sheetName === first.activeSheet) {
      sheets.push({ name: sheetName, rows: updatedRows });
    } else {
      const other = await parseOdsSheet(originalOdsBytes, sheetName);
      sheets.push({ name: sheetName, rows: other.rows });
    }
  }
  return serializeOdsBytesWeb(sheets);
}
