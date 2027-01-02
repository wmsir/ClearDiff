import type { TextFileDocument, TextFileStats } from '../types';
import { tr as trWeb } from '../../i18n';
import {
  documentExtractionNote,
  documentKindFromPath,
  extractDocumentFromBytes,
} from '../../utils/documentText';
import { detectLanguage } from '../../utils/format';
import {
  extractZipEntry,
  parseZipIndex,
  type ZipArchiveIndex,
} from '../zipXlsxWeb';
import {
  assertFullReadableWeb,
  base64ToBytes,
  bytesToBase64,
  canSliceReadWeb,
  createAbortError,
  DEMO_FILES,
  DEMO_MTIMES,
  decUtf8,
  encUtf8,
  ensureDemoSeeded,
  friendlyReadError,
  FULL_READ_LIMIT_BYTES,
  getHarmonyBridge,
  guessMimeFromPath,
  isHarmonyCancelError,
  LARGE_FILE_THRESHOLD_BYTES,
  readSliceNativeWeb,
  SLICE_CHUNK_BYTES,
  statFileWeb,
  triggerBrowserBlobDownload,
} from './bridgeDemo';
import { DEMO_GIT_WORKING_TREE } from './gitDemo';
import { readGitFileContentWeb } from './gitEngineWeb';

export interface ByteSourceWeb {
  size: number;
  read(offset: number, length: number): Promise<Uint8Array>;
}

/**
 * Open a random-access byte source. Large native files (or preferSlice) are read lazily in slices;
 * everything else is read fully once. Errors are surfaced (never converted into empty data).
 */
export async function openByteSourceWeb(path: string, preferSlice = false): Promise<ByteSourceWeb> {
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
export async function compareFilesChunkedWeb(leftPath: string, rightPath: string, signal?: AbortSignal): Promise<boolean> {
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

export async function loadZipIndexWeb(archivePath: string): Promise<ZipArchiveIndex> {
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
      const doc = await readGitFileContentWeb(repoRoot, gitRef, relPath);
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
    const doc = await readGitFileContentWeb('demo://git/cleardiff-demo', 'WORKING_TREE', relPath);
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

export async function sha256BytesWeb(bytes: Uint8Array): Promise<string> {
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
export const FINGERPRINT_THRESHOLD_BYTES = 64 * 1024;

/** Fast 24 KB head + mid + tail pre-filter hash for large files. */
export async function quickFingerprintFileWeb(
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
export async function hashFileStreamingWeb(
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

// --- Pure-TS Synchronous RFC 1321 MD5 ---

const MD5_SHIFTS_ENC = new Uint8Array([
  7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
  5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
  4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
  6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
]);

const MD5_K_ENC = (() => {
  const k = new Uint32Array(64);
  for (let i = 0; i < 64; i++) {
    k[i] = Math.floor(Math.abs(Math.sin(i + 1)) * 0x100000000) >>> 0;
  }
  return k;
})();

function md5WordToLeHex(w: number): string {
  return (
    (w & 0xff).toString(16).padStart(2, '0') +
    ((w >>> 8) & 0xff).toString(16).padStart(2, '0') +
    ((w >>> 16) & 0xff).toString(16).padStart(2, '0') +
    ((w >>> 24) & 0xff).toString(16).padStart(2, '0')
  );
}

/** Synchronous pure-TypeScript RFC 1321 MD5 returning 32-char lowercase hex. */
export function computeMd5HexWeb(bytes: Uint8Array): string {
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
      const sum = (a + f + MD5_K_ENC[i] + m[g]) >>> 0;
      const s = MD5_SHIFTS_ENC[i];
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

  return md5WordToLeHex(a0) + md5WordToLeHex(b0) + md5WordToLeHex(c0) + md5WordToLeHex(d0);
}


