/**
 * Office / PDF body-text extraction for the HarmonyOS and browser engines.
 * Desktop builds use the Rust extractor; this module keeps the same comparison rules:
 * accepted Word revisions, no headers/footers/images, and no write-back onto the original package.
 */
import { extractZipEntry, parseZipIndex } from '../api/zipXlsxWeb';
import {
  documentExtractionNote as baseDocumentExtractionNote,
  documentKindFromPath as baseDocumentKindFromPath,
  plainExportName as basePlainExportName,
  type DocumentFormatId as BaseDocumentFormatId,
} from './documentKinds';

export type DocumentFormatId = BaseDocumentFormatId | 'ofd' | 'epub';
export type DocumentFormat = DocumentFormatId;

export function documentKindFromPath(path: string): DocumentFormatId | null {
  const base = baseDocumentKindFromPath(path);
  if (base) return base;
  const fileName = (path || '').split(/[\\/]/).pop() || path || '';
  const dot = fileName.lastIndexOf('.');
  if (dot < 0) return null;
  const ext = fileName.slice(dot + 1).toLowerCase();
  if (ext === 'ofd') return 'ofd';
  if (ext === 'epub') return 'epub';
  return null;
}

export function isDocumentPath(path: string): boolean {
  return documentKindFromPath(path) != null;
}

export function plainExportName(path: string): string {
  const kind = documentKindFromPath(path);
  if (kind === 'ofd' || kind === 'epub') {
    const base = ((path || '').split(/[\\/]/).pop() || 'document').replace(/\.(ofd|epub)$/i, '');
    return `${base || 'document'}.txt`;
  }
  return basePlainExportName(path);
}

export function documentExtractionNote(kind: DocumentFormat, isEn = false): string {
  if (kind === 'ofd') {
    return isEn
      ? 'OFD fixed-layout document text extracted read-only page by page (stamps and images are not included)'
      : '已按页提取 OFD 版式文档正文（只读，不含签章与图像）';
  }
  if (kind === 'epub') {
    return isEn
      ? 'EPUB e-book text extracted read-only in spine reading order (images are not included)'
      : '已按目录阅读顺序提取 EPUB 电子书正文（只读，不含图片）';
  }
  return baseDocumentExtractionNote(kind, isEn);
}

const MAX_DOC_ZIP_ENTRIES = 20_000;
const MAX_OFD_PAGES = 10_000;
const MAX_EPUB_SPINE_ITEMS = 5_000;

const MAX_DOC_DECOMPRESSED_BYTES = 48 * 1024 * 1024; // 48 MiB cumulative XML / PDF budget
const MAX_MEDIA_MANIFEST_BYTES = 64 * 1024 * 1024; // 64 MiB cumulative embedded media hash budget
const MAX_CFBF_STREAM_BYTES = 32 * 1024 * 1024; // 32 MiB per OLE2 / CFBF stream
const MAX_PDF_STREAM_BYTES = 16 * 1024 * 1024; // 16 MiB per PDF FlateDecode stream
const MAX_EXTRACTED_CHARS = 8_000_000;
const MAX_BFRANGE_SPAN = 65_536;

export interface ExtractDocumentOptions {
  /** Include Word headers/footers/comments and slide speaker notes (default true). */
  includeCommentsAndHeaders?: boolean;
  /** Emit deterministic heading, alignment/indent, run style, and table merge annotations (default false). */
  includeFormatting?: boolean;
  /** Append sorted embedded media inventory with byte size and SHA-256 prefix (default false). */
  includeMediaManifest?: boolean;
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

/** Synchronous zero-dependency SHA-256 returning lowercase 64-char hex (identical across all runtimes). */
export function sha256Hex(data: Uint8Array): string {
  const len = data.byteLength;
  const bitLenHi = Math.floor((len * 8) / 0x100000000);
  const bitLenLo = (len * 8) >>> 0;
  const paddedLen = ((len + 9 + 63) & ~63);
  const buf = new Uint8Array(paddedLen);
  buf.set(data, 0);
  buf[len] = 0x80;
  const view = new DataView(buf.buffer);
  view.setUint32(paddedLen - 8, bitLenHi >>> 0, false);
  view.setUint32(paddedLen - 4, bitLenLo, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;
  const w = new Uint32Array(64);

  for (let off = 0; off < paddedLen; off += 64) {
    for (let i = 0; i < 16; i++) {
      w[i] = view.getUint32(off + i * 4, false);
    }
    for (let i = 16; i < 64; i++) {
      const s0 =
        ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^
        ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^
        (w[i - 15] >>> 3);
      const s1 =
        ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^
        ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^
        (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }
    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }
  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((n) => n.toString(16).padStart(8, '0'))
    .join('');
}

// Hoisted reusable TextDecoders eliminate hundreds of thousands of per-token allocations in RTF/PDF.
const LATIN1_DECODER = new TextDecoder('latin1');
const UTF16BE_DECODER = new TextDecoder('utf-16be');
const DECODER_CACHE = new Map<string, TextDecoder>();
function getCachedDecoder(label: string): TextDecoder {
  let dec = DECODER_CACHE.get(label);
  if (!dec) {
    try {
      dec = new TextDecoder(label);
    } catch {
      dec = DECODER_CACHE.get('windows-1252') ?? new TextDecoder('windows-1252');
    }
    DECODER_CACHE.set(label, dec);
  }
  return dec;
}

async function collectOoxmlMediaManifest(
  index: ReturnType<typeof parseZipIndex>,
  mediaPrefix: string,
): Promise<string[]> {
  const prefixLower = mediaPrefix.toLowerCase();
  const matched = index.entries
    .filter((entry) => {
      if (entry.isDir) return false;
      const norm = entry.relPath.replace(/\\/g, '/');
      return norm.toLowerCase().startsWith(prefixLower) && norm.length > prefixLower.length;
    })
    .map((entry) => ({
      norm: entry.relPath.replace(/\\/g, '/'),
      relPath: entry.relPath,
    }))
    .sort((a, b) => (a.norm < b.norm ? -1 : a.norm > b.norm ? 1 : 0));

  const lines: string[] = [];
  let totalBytes = 0;
  for (const item of matched) {
    const raw = await extractZipEntry(index, item.relPath);
    totalBytes += raw.byteLength;
    if (totalBytes > MAX_MEDIA_MANIFEST_BYTES) {
      throw new Error(
        `嵌入媒体总大小超出安全上限 (64 MB) / Embedded media total size exceeds safety limit (64 MB): ${item.norm}`,
      );
    }
    const prefix16 = sha256Hex(raw).slice(0, 16);
    lines.push(`[Media] ${item.norm} (${raw.byteLength}B, sha256=${prefix16})`);
  }
  return lines;
}

function appendMediaManifest(base: string, manifest: string[]): string {
  if (manifest.length === 0) return base;
  const block = `--- Embedded Media ---\n${manifest.join('\n')}`;
  return base ? `${base}\n\n${block}` : block;
}

async function extractOoxmlPackage(
  bytes: Uint8Array,
  singleEntry: string,
  slides: boolean,
  options?: ExtractDocumentOptions,
): Promise<string> {
  const includeExtras = options?.includeCommentsAndHeaders !== false;
  const includeFormatting = options?.includeFormatting === true;
  const includeMediaManifest = options?.includeMediaManifest === true;
  const extractXml = (xml: string) =>
    extractWordprocessingXml(xml, { includeFormatting });

  const index = parseZipIndex(bytes);
  const dec = new TextDecoder('utf-8');
  let totalXmlBytes = 0;

  const readEntryLimited = async (rel: string): Promise<string | null> => {
    const match = index.entries.find((item) => item.relPath.toLowerCase() === rel.toLowerCase());
    if (!match) return null;
    const raw = await extractZipEntry(index, match.relPath);
    totalXmlBytes += raw.byteLength;
    if (totalXmlBytes > MAX_DOC_DECOMPRESSED_BYTES) {
      throw new Error(
        `文档 XML 解压体积超出安全上限 (48 MB) / Document XML decompressed size exceeds safety limit (48 MB): ${rel}`,
      );
    }
    return dec.decode(raw);
  };

  if (!slides) {
    const mainXml = await readEntryLimited(singleEntry);
    if (mainXml === null) {
      throw new Error(`文档压缩包中缺少 ${singleEntry} / Document package is missing ${singleEntry}`);
    }
    let out = normalizeExtracted(extractXml(mainXml));
    if (includeExtras && singleEntry.toLowerCase() === 'word/document.xml') {
      const headerEntries = index.entries
        .map((e) => e.relPath)
        .filter((rel) => /^word\/header.*\.xml$/i.test(rel))
        .sort();
      const footerEntries = index.entries
        .map((e) => e.relPath)
        .filter((rel) => /^word\/footer.*\.xml$/i.test(rel))
        .sort();

      const headersTxt: string[] = [];
      for (const hRel of headerEntries) {
        const hXml = await readEntryLimited(hRel);
        if (hXml !== null) {
          const t = normalizeExtracted(extractXml(hXml));
          if (t) headersTxt.push(t);
        }
      }
      if (headersTxt.length > 0) {
        out += `\n\n--- Headers ---\n${headersTxt.join('\n')}`;
      }

      const footersTxt: string[] = [];
      for (const fRel of footerEntries) {
        const fXml = await readEntryLimited(fRel);
        if (fXml !== null) {
          const t = normalizeExtracted(extractXml(fXml));
          if (t) footersTxt.push(t);
        }
      }
      if (footersTxt.length > 0) {
        out += `\n\n--- Footers ---\n${footersTxt.join('\n')}`;
      }

      const commentsXml = await readEntryLimited('word/comments.xml');
      if (commentsXml !== null) {
        const commentsTxt = normalizeExtracted(extractXml(commentsXml));
        if (commentsTxt) {
          out += `\n\n--- Comments ---\n${commentsTxt}`;
        }
      }
    }
    if (includeMediaManifest && singleEntry.toLowerCase() === 'word/document.xml') {
      const manifest = await collectOoxmlMediaManifest(index, 'word/media/');
      out = appendMediaManifest(out, manifest);
    }
    return out;
  }

  const slideEntries = index.entries
    .map((entry) => entry.relPath)
    .filter((rel) => /^ppt\/slides\/slide\d+\.xml$/i.test(rel))
    .sort((a, b) => slideNum(a) - slideNum(b));
  if (slideEntries.length === 0) {
    throw new Error('演示文稿中没有幻灯片正文 / Presentation has no slide text');
  }
  const parts: string[] = [];
  let totalChars = 0;
  for (const rel of slideEntries) {
    const slideXml = await readEntryLimited(rel);
    if (slideXml === null) continue;
    let slideText = normalizeExtracted(extractXml(slideXml));
    if (includeExtras) {
      const num = slideNum(rel);
      const notesXml = await readEntryLimited(`ppt/notesSlides/notesSlide${num}.xml`);
      if (notesXml !== null) {
        const notesTxt = normalizeExtracted(extractXml(notesXml));
        if (notesTxt) {
          slideText = slideText ? `${slideText}\n[Notes] ${notesTxt}` : `[Notes] ${notesTxt}`;
        }
      }
    }
    if (!slideText) continue;
    if (totalChars + slideText.length > MAX_EXTRACTED_CHARS) {
      parts.push(slideText.slice(0, Math.max(0, MAX_EXTRACTED_CHARS - totalChars)));
      totalChars = MAX_EXTRACTED_CHARS + 1;
      break;
    }
    parts.push(slideText);
    totalChars += slideText.length;
  }
  let out = parts.join('\n');
  if (includeMediaManifest) {
    const manifest = await collectOoxmlMediaManifest(index, 'ppt/media/');
    out = appendMediaManifest(out, manifest);
  }
  return out;
}

export async function extractDocumentFromBytes(
  fileName: string,
  bytes: Uint8Array,
  options?: ExtractDocumentOptions,
): Promise<{ format: DocumentFormatId; text: string } | null> {
  const format = documentKindFromPath(fileName);
  if (!format) return null;
  let text = '';
  if (format === 'docx') {
    text = await extractOoxmlPackage(bytes, 'word/document.xml', false, options);
  } else if (format === 'doc') {
    text = await extractLegacyDoc(bytes);
  } else if (format === 'pptx') {
    text = await extractOoxmlPackage(bytes, '', true, options);
  } else if (format === 'ppt') {
    text = await extractLegacyPpt(bytes);
  } else if (format === 'odt' || format === 'odp') {
    text = extractOdfXml(await readZipText(bytes, 'content.xml'));
  } else if (format === 'rtf') {
    text = extractRtfText(bytes);
  } else if (format === 'ofd') {
    text = await extractOfdPackage(bytes);
  } else if (format === 'epub') {
    text = await extractEpubPackage(bytes);
  } else {
    text = await extractPdfText(bytes);
    if (!text.trim()) {
      throw new Error(
        'PDF 中没有可提取的文本层，可能是扫描件、已加密，或使用了尚未支持的字体编码。请改用视觉对比或十六进制对比，或另存为 DOCX。 / This PDF has no extractable text layer (it may be scanned, encrypted, or use an unsupported font encoding). Use Visual Compare, Hex Compare, or save as DOCX.',
      );
    }
  }
  let normalized = normalizeExtracted(text);
  if (normalized.length > MAX_EXTRACTED_CHARS) {
    normalized =
      normalized.slice(0, MAX_EXTRACTED_CHARS) +
      '\n\n[截断：提取文本超过 800 万字符 / truncated at 8,000,000 characters]';
  }
  return { format, text: normalized };
}

function slideNum(path: string): number {
  const match = /slide(\d+)\.xml$/i.exec(path);
  return match ? Number(match[1]) : 0;
}

async function readZipText(bytes: Uint8Array, entry: string): Promise<string> {
  const index = parseZipIndex(bytes);
  const match = index.entries.find((item) => item.relPath.toLowerCase() === entry.toLowerCase());
  if (!match) {
    throw new Error(`文档压缩包中缺少 ${entry} / Document package is missing ${entry}`);
  }
  const raw = await extractZipEntry(index, match.relPath);
  if (raw.byteLength > MAX_DOC_DECOMPRESSED_BYTES) {
    throw new Error(
      `文档 XML 解压体积超出安全上限 (48 MB) / Document XML decompressed size exceeds safety limit (48 MB): ${entry}`,
    );
  }
  return new TextDecoder('utf-8').decode(raw);
}

export function normalizeExtracted(text: string): string {
  const unified = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const lines = unified.split('\n');
  const out: string[] = [];
  let blank = 0;
  for (const line of lines) {
    const trimmed = line.trimEnd();
    if (!trimmed) {
      blank += 1;
      if (blank <= 2) out.push('');
      continue;
    }
    blank = 0;
    out.push(trimmed);
  }
  return out.join('\n').trim();
}

function xmlUnescape(input: string): string {
  return input.replace(/&(#x[0-9a-fA-F]+|#\d+|amp|lt|gt|quot|apos);/g, (all, ent: string) => {
    if (ent === 'amp') return '&';
    if (ent === 'lt') return '<';
    if (ent === 'gt') return '>';
    if (ent === 'quot') return '"';
    if (ent === 'apos') return "'";
    if (ent.startsWith('#x') || ent.startsWith('#X')) {
      const code = Number.parseInt(ent.slice(2), 16);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff ? String.fromCodePoint(code) : all;
    }
    if (ent.startsWith('#')) {
      const code = Number.parseInt(ent.slice(1), 10);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff ? String.fromCodePoint(code) : all;
    }
    return all;
  });
}

interface XmlTag {
  raw: string;
  local: string;
  closing: boolean;
  selfClosing: boolean;
}

function localName(tagBody: string): string {
  let start = 0;
  const len = tagBody.length;
  while (start < len && tagBody.charCodeAt(start) <= 32) start++;
  while (start < len && tagBody.charCodeAt(start) === 47) start++; // leading '/'
  let end = start;
  while (end < len) {
    const c = tagBody.charCodeAt(end);
    if (c <= 32 || c === 47) break;
    end++;
  }
  const colon = tagBody.lastIndexOf(':', end - 1);
  return colon >= start ? tagBody.slice(colon + 1, end) : tagBody.slice(start, end);
}

function parseTag(raw: string): XmlTag {
  let start = 0;
  let end = raw.length;
  while (start < end && raw.charCodeAt(start) <= 32) start++;
  while (end > start && raw.charCodeAt(end - 1) <= 32) end--;
  return {
    raw,
    local: localName(raw),
    closing: start < end && raw.charCodeAt(start) === 47,
    selfClosing: end > start && raw.charCodeAt(end - 1) === 47,
  };
}

/** O(trailing spaces) tail trimmer over a string chunk array — avoids O(N²) full-string regex rescans. */
function trimTrailingSpacesParts(parts: string[], alsoTabs = false): number {
  let removed = 0;
  while (parts.length > 0) {
    const last = parts[parts.length - 1];
    let end = last.length;
    while (end > 0) {
      const c = last.charCodeAt(end - 1);
      if (c === 32 || (alsoTabs && c === 9)) end--;
      else break;
    }
    if (end === last.length) break;
    removed += last.length - end;
    if (end === 0) {
      parts.pop();
    } else {
      parts[parts.length - 1] = last.slice(0, end);
      break;
    }
  }
  return removed;
}

function plainInner(inner: string): string {
  const cleaned = inner.replace(/^\uFEFF/, '');
  if (!cleaned.includes('<![CDATA[')) {
    return xmlUnescape(cleaned);
  }
  const out: string[] = [];
  let pos = 0;
  while (pos < cleaned.length) {
    const cdataStart = cleaned.indexOf('<![CDATA[', pos);
    if (cdataStart < 0) {
      out.push(xmlUnescape(cleaned.slice(pos)));
      break;
    }
    if (cdataStart > pos) {
      out.push(xmlUnescape(cleaned.slice(pos, cdataStart)));
    }
    const cdataEnd = cleaned.indexOf(']]>', cdataStart + 9);
    if (cdataEnd < 0) {
      out.push(cleaned.slice(cdataStart + 9));
      break;
    }
    out.push(cleaned.slice(cdataStart + 9, cdataEnd));
    pos = cdataEnd + 3;
  }
  return out.join('');
}

/** Word / PowerPoint text. Deletions and <mc:Fallback> branches are dropped; insertions are kept. */
export function extractWordprocessingXml(
  xml: string,
  options?: { includeFormatting?: boolean },
): string {
  if (options?.includeFormatting) {
    return extractWordprocessingXmlRich(xml);
  }
  const src = xml.charCodeAt(0) === 0xfeff ? xml.slice(1) : xml;
  const parts: string[] = [];
  let outLen = 0;
  let pos = 0;
  let delDepth = 0;
  let fallbackDepth = 0;
  let cellDepth = 0;
  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };
  while (pos < src.length && outLen <= MAX_EXTRACTED_CHARS) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', pos)) {
      const end = src.indexOf(']]>', pos + 9);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    if (tag.local === 'Fallback') {
      if (tag.closing) fallbackDepth = Math.max(0, fallbackDepth - 1);
      else if (!tag.selfClosing) fallbackDepth += 1;
      continue;
    }
    if (fallbackDepth > 0) continue;
    if (tag.local === 'del') {
      if (tag.closing) delDepth = Math.max(0, delDepth - 1);
      else if (!tag.selfClosing) delDepth += 1;
      continue;
    }
    if (tag.local === 'tc' || tag.local === 'table-cell') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        if (delDepth === 0) {
          outLen -= trimTrailingSpacesParts(parts);
          push('\t');
        }
      } else if (!tag.selfClosing) cellDepth += 1;
      continue;
    }
    if (delDepth > 0) continue;
    if (tag.closing && (tag.local === 'tr' || tag.local === 'table-row')) {
      outLen -= trimTrailingSpacesParts(parts);
      push('\n');
      continue;
    }
    if (tag.closing && (tag.local === 'p' || tag.local === 'h')) {
      push(cellDepth > 0 ? ' ' : '\n');
      continue;
    }
    if (!tag.closing && (tag.local === 'tab' || tag.local === 'br' || tag.local === 'cr')) {
      push(tag.local === 'tab' ? '\t' : '\n');
      continue;
    }
    if (!tag.closing && tag.local === 't' && !tag.selfClosing) {
      const taken = takeUntilCloseTAt(src, pos);
      pos = taken.nextPos;
      push(plainInner(taken.inner));
    }
  }
  return parts.join('');
}

function findXmlAttr(tagRaw: string, localKey: string): string | null {
  const len = tagRaw.length;
  let i = 0;
  while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
  if (i < len && tagRaw.charCodeAt(i) === 47) return null; // closing tag
  // Skip tag name
  while (i < len && tagRaw.charCodeAt(i) > 32 && tagRaw.charCodeAt(i) !== 47) i++;

  while (i < len) {
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len || tagRaw.charCodeAt(i) === 47) break;
    const nameStart = i;
    while (
      i < len &&
      tagRaw.charCodeAt(i) !== 61 &&
      tagRaw.charCodeAt(i) > 32 &&
      tagRaw.charCodeAt(i) !== 47
    ) {
      i++;
    }
    const nameEnd = i;
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len || tagRaw.charCodeAt(i) !== 61) continue;
    i++; // '='
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len) break;
    const quote = tagRaw.charCodeAt(i);
    if (quote !== 34 && quote !== 39) {
      while (i < len && tagRaw.charCodeAt(i) > 32 && tagRaw.charCodeAt(i) !== 47) i++;
      continue;
    }
    i++;
    const valStart = i;
    while (i < len && tagRaw.charCodeAt(i) !== quote) i++;
    const valEnd = i;
    if (i < len && tagRaw.charCodeAt(i) === quote) i++;

    const attrName = tagRaw.slice(nameStart, nameEnd);
    const colon = attrName.lastIndexOf(':');
    const attrLocal = colon >= 0 ? attrName.slice(colon + 1) : attrName;
    if (attrLocal === localKey) {
      return xmlUnescape(tagRaw.slice(valStart, valEnd));
    }
  }
  return null;
}

function parseOoxmlBoolDefaultTrue(tagRaw: string): boolean {
  const val = findXmlAttr(tagRaw, 'val');
  if (val === null) return true;
  const low = val.trim().toLowerCase();
  return low !== '0' && low !== 'false' && low !== 'off' && low !== 'none';
}

function parseOoxmlHeadingStyle(val: string): number | null {
  const trimmed = val.trim();
  const lower = trimmed.toLowerCase();
  if (lower === 'title') return 1;
  if (lower === 'subtitle') return 2;
  if (lower.startsWith('heading')) {
    const rest = lower.slice(7).replace(/^[ _-]+/, '');
    if (rest.length === 1 && rest >= '1' && rest <= '6') return Number(rest);
  }
  if (lower.length === 2 && lower[0] === 'h' && lower[1] >= '1' && lower[1] <= '6') {
    return Number(lower[1]);
  }
  if (trimmed.startsWith('标题')) {
    const rest = trimmed.slice(2).replace(/^[ _-]+/, '');
    if (rest.length === 1 && rest >= '1' && rest <= '6') return Number(rest);
  }
  return null;
}

function normalizeOoxmlAlign(val: string): string | null {
  switch (val.trim().toLowerCase()) {
    case 'left':
    case 'start':
    case 'l':
      return 'left';
    case 'center':
    case 'ctr':
      return 'center';
    case 'right':
    case 'end':
    case 'r':
      return 'right';
    case 'both':
    case 'distribute':
    case 'justify':
    case 'just':
    case 'dist':
      return 'justify';
    default:
      return null;
  }
}

function normalizeOoxmlHexColor(val: string): string | null {
  const cleaned = val.trim().replace(/^#/, '');
  if (/^[0-9a-fA-F]{6}$/.test(cleaned)) {
    return `#${cleaned.toUpperCase()}`;
  }
  return null;
}

function formatTenthsPt(tenths: number): string {
  if (tenths % 10 === 0) return `${Math.floor(tenths / 10)}pt`;
  return `${Math.floor(tenths / 10)}.${tenths % 10}pt`;
}

function parsePositiveInt(val: string | null): number | null {
  if (val === null) return null;
  const t = val.trim();
  if (!/^-?\d+$/.test(t)) return null;
  const n = Number.parseInt(t, 10);
  return Number.isSafeInteger(n) && n > 0 ? n : null;
}

interface CellMergeState {
  colspan: number | null;
  vmerge: 'start' | 'cont' | null;
  markersEmitted: boolean;
}

function formatCellMarkers(cell: CellMergeState): string {
  const parts: string[] = [];
  if (cell.colspan !== null && cell.colspan > 1) {
    parts.push(`[colspan=${cell.colspan}]`);
  }
  if (cell.vmerge !== null) {
    parts.push(`[vMerge=${cell.vmerge}]`);
  }
  return parts.join(' ');
}

interface RunStyleState {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  font: string | null;
  sizeTenthsPt: number | null;
  color: string | null;
}

function emptyRunStyle(): RunStyleState {
  return {
    bold: false,
    italic: false,
    underline: false,
    strike: false,
    font: null,
    sizeTenthsPt: null,
    color: null,
  };
}

function formatRunStyle(style: RunStyleState): string | null {
  const parts: string[] = [];
  if (style.bold) parts.push('bold');
  if (style.italic) parts.push('italic');
  if (style.underline) parts.push('underline');
  if (style.strike) parts.push('strike');
  if (style.font) parts.push(`font=${style.font}`);
  if (style.sizeTenthsPt !== null && style.sizeTenthsPt > 0) {
    parts.push(`size=${formatTenthsPt(style.sizeTenthsPt)}`);
  }
  if (style.color) parts.push(`color=${style.color}`);
  return parts.length > 0 ? parts.join(', ') : null;
}

interface RichParagraphState {
  heading: number | null;
  align: string | null;
  indentTenthsPt: number | null;
  buf: string;
  activeStyle: string | null;
  hasVisibleText: boolean;
}

function emptyParagraph(heading: number | null): RichParagraphState {
  return {
    heading,
    align: null,
    indentTenthsPt: null,
    buf: '',
    activeStyle: null,
    hasVisibleText: false,
  };
}

function applyPptxPprAttrs(tagRaw: string, para: RichParagraphState): void {
  const algn = findXmlAttr(tagRaw, 'algn');
  if (algn !== null) {
    const norm = normalizeOoxmlAlign(algn);
    if (norm) para.align = norm;
  }
  const emu = parsePositiveInt(findXmlAttr(tagRaw, 'marL')) ?? parsePositiveInt(findXmlAttr(tagRaw, 'indent'));
  if (emu !== null) {
    const tenths = Math.floor((emu * 10 + 6350) / 12700);
    if (tenths > 0) para.indentTenthsPt = tenths;
  }
}

function applyPptxRprAttrs(tagRaw: string, run: RunStyleState): void {
  const b = findXmlAttr(tagRaw, 'b');
  if (b !== null) {
    const low = b.trim().toLowerCase();
    run.bold = low === '1' || low === 'true';
  }
  const it = findXmlAttr(tagRaw, 'i');
  if (it !== null) {
    const low = it.trim().toLowerCase();
    run.italic = low === '1' || low === 'true';
  }
  const u = findXmlAttr(tagRaw, 'u');
  if (u !== null) {
    const low = u.trim().toLowerCase();
    run.underline = low !== '' && low !== 'none' && low !== '0' && low !== 'false';
  }
  const s = findXmlAttr(tagRaw, 'strike');
  if (s !== null) {
    const low = s.trim().toLowerCase();
    run.strike = low !== '' && low !== 'nostrike' && low !== 'none' && low !== '0';
  }
  const sz = parsePositiveInt(findXmlAttr(tagRaw, 'sz'));
  if (sz !== null) {
    run.sizeTenthsPt = Math.floor((sz + 5) / 10);
  }
}

function extractWordprocessingXmlRich(xml: string): string {
  const src = xml.charCodeAt(0) === 0xfeff ? xml.slice(1) : xml;
  const parts: string[] = [];
  let outLen = 0;
  let pos = 0;
  let delDepth = 0;
  let fallbackDepth = 0;
  let shapeDepth = 0;
  let shapeHeading: number | null = null;
  const cellStack: CellMergeState[] = [];
  let inTcPr = false;
  let inPara = false;
  let inPPr = false;
  let inRun = false;
  let inRPr = false;
  let inSolidFill = false;
  let para = emptyParagraph(null);
  let currentRun = emptyRunStyle();

  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };

  while (pos < src.length && outLen <= MAX_EXTRACTED_CHARS) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', pos)) {
      const end = src.indexOf(']]>', pos + 9);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);

    if (tag.local === 'del') {
      if (tag.closing) delDepth = Math.max(0, delDepth - 1);
      else if (!tag.selfClosing) delDepth += 1;
      continue;
    }
    if (tag.local === 'Fallback') {
      if (tag.closing) fallbackDepth = Math.max(0, fallbackDepth - 1);
      else if (!tag.selfClosing) fallbackDepth += 1;
      continue;
    }
    if (tag.local === 'tc' || tag.local === 'table-cell') {
      if (tag.closing) {
        inTcPr = false;
        const popped = cellStack.pop();
        if (delDepth === 0 && fallbackDepth === 0) {
          if (popped && !popped.markersEmitted) {
            const markers = formatCellMarkers(popped);
            if (markers) push(markers);
          }
          outLen -= trimTrailingSpacesParts(parts);
          push('\t');
        }
      } else if (!tag.selfClosing) {
        const cell: CellMergeState = { colspan: null, vmerge: null, markersEmitted: false };
        const gs = parsePositiveInt(findXmlAttr(tag.raw, 'gridSpan'));
        if (gs !== null && gs > 1) cell.colspan = gs;
        const rs = parsePositiveInt(findXmlAttr(tag.raw, 'rowSpan'));
        if (rs !== null && rs > 1) cell.vmerge = 'start';
        const vm = findXmlAttr(tag.raw, 'vMerge');
        if (vm !== null) {
          const low = vm.trim().toLowerCase();
          if (low === '1' || low === 'true') cell.vmerge = 'cont';
        }
        cellStack.push(cell);
      }
      continue;
    }
    if (delDepth > 0 || fallbackDepth > 0) continue;

    // PowerPoint shape / title placeholder heading detection
    if (tag.local === 'sp') {
      if (tag.closing) {
        shapeDepth = Math.max(0, shapeDepth - 1);
        if (shapeDepth === 0) shapeHeading = null;
      } else if (!tag.selfClosing) {
        shapeDepth += 1;
      }
      continue;
    }
    if (!tag.closing && tag.local === 'ph' && shapeDepth > 0) {
      const phType = findXmlAttr(tag.raw, 'type');
      if (phType !== null) {
        const low = phType.trim().toLowerCase();
        if (low === 'title' || low === 'ctrtitle') shapeHeading = 1;
        else if (low === 'subtitle') shapeHeading = 2;
      }
      continue;
    }

    // Table cell properties (<w:tcPr>)
    if (tag.local === 'tcPr') {
      if (tag.closing) inTcPr = false;
      else if (!tag.selfClosing) inTcPr = true;
      continue;
    }
    if (inTcPr && !tag.closing) {
      const cell = cellStack[cellStack.length - 1];
      if (cell) {
        if (tag.local === 'gridSpan') {
          const n = parsePositiveInt(findXmlAttr(tag.raw, 'val'));
          if (n !== null && n > 1) cell.colspan = n;
        } else if (tag.local === 'vMerge') {
          const val = findXmlAttr(tag.raw, 'val');
          if (val !== null && val.trim().toLowerCase() === 'restart') {
            cell.vmerge = 'start';
          } else {
            cell.vmerge = 'cont';
          }
        }
      }
      continue;
    }

    if (tag.closing && (tag.local === 'tr' || tag.local === 'table-row')) {
      outLen -= trimTrailingSpacesParts(parts);
      push('\n');
      continue;
    }

    // Paragraph boundaries
    if (tag.local === 'p' || tag.local === 'h') {
      if (tag.closing) {
        inPara = false;
        inPPr = false;
        inRun = false;
        inRPr = false;
        inSolidFill = false;
        currentRun = emptyRunStyle();

        if (para.hasVisibleText || para.buf.trim().length > 0) {
          const cell = cellStack[cellStack.length - 1];
          if (cell && !cell.markersEmitted) {
            const markers = formatCellMarkers(cell);
            if (markers) push(`${markers} `);
            cell.markersEmitted = true;
          }
          const prefixes: string[] = [];
          if (para.heading !== null) prefixes.push(`[H${para.heading}]`);
          const alignParts: string[] = [];
          if (para.align) alignParts.push(para.align);
          if (para.indentTenthsPt !== null) {
            alignParts.push(`indent=${formatTenthsPt(para.indentTenthsPt)}`);
          }
          if (alignParts.length > 0) {
            prefixes.push(`[Align: ${alignParts.join(', ')}]`);
          }
          if (prefixes.length > 0) {
            push(`${prefixes.join(' ')} `);
          }
          push(para.buf);
          push(cellStack.length > 0 ? ' ' : '\n');
        } else if (cellStack.length === 0) {
          push('\n');
        }
        para = emptyParagraph(null);
      } else if (tag.selfClosing) {
        if (cellStack.length === 0) push('\n');
      } else {
        inPara = true;
        inPPr = false;
        para = emptyParagraph(shapeHeading);
      }
      continue;
    }

    // Paragraph properties (<w:pPr> / <a:pPr>)
    if (tag.local === 'pPr') {
      if (tag.closing) {
        inPPr = false;
      } else if (inPara) {
        applyPptxPprAttrs(tag.raw, para);
        if (!tag.selfClosing) inPPr = true;
      }
      continue;
    }
    if (inPPr && !tag.closing) {
      if (tag.local === 'pStyle') {
        const val = findXmlAttr(tag.raw, 'val');
        if (val !== null) {
          const lvl = parseOoxmlHeadingStyle(val);
          if (lvl !== null) para.heading = lvl;
        }
      } else if (tag.local === 'outlineLvl') {
        if (para.heading === null) {
          const val = findXmlAttr(tag.raw, 'val');
          if (val !== null && /^\d+$/.test(val.trim())) {
            const n = Number.parseInt(val.trim(), 10);
            if (n >= 0 && n <= 5) para.heading = n + 1;
          }
        }
      } else if (tag.local === 'jc') {
        const val = findXmlAttr(tag.raw, 'val');
        if (val !== null) {
          const norm = normalizeOoxmlAlign(val);
          if (norm) para.align = norm;
        }
      } else if (tag.local === 'ind') {
        const tw =
          parsePositiveInt(findXmlAttr(tag.raw, 'left')) ??
          parsePositiveInt(findXmlAttr(tag.raw, 'start')) ??
          parsePositiveInt(findXmlAttr(tag.raw, 'firstLine')) ??
          parsePositiveInt(findXmlAttr(tag.raw, 'hanging'));
        if (tw !== null) {
          const tenths = Math.floor((tw * 10 + 10) / 20);
          if (tenths > 0) para.indentTenthsPt = tenths;
        }
      }
      continue;
    }

    // Run boundaries (<w:r> / <a:r>)
    if (tag.local === 'r') {
      if (tag.closing) {
        inRun = false;
        inRPr = false;
        inSolidFill = false;
        currentRun = emptyRunStyle();
      } else if (!tag.selfClosing) {
        inRun = true;
        inRPr = false;
        inSolidFill = false;
        currentRun = emptyRunStyle();
      }
      continue;
    }

    // Run properties (<w:rPr> / <a:rPr>)
    if (tag.local === 'rPr') {
      if (tag.closing) {
        inRPr = false;
        inSolidFill = false;
      } else if (inRun && !inPPr) {
        applyPptxRprAttrs(tag.raw, currentRun);
        if (!tag.selfClosing) inRPr = true;
      }
      continue;
    }
    if (inRPr) {
      if (tag.local === 'solidFill') {
        if (tag.closing) inSolidFill = false;
        else if (!tag.selfClosing) inSolidFill = true;
        continue;
      }
      if (!tag.closing) {
        if (tag.local === 'b') {
          currentRun.bold = parseOoxmlBoolDefaultTrue(tag.raw);
        } else if (tag.local === 'i') {
          currentRun.italic = parseOoxmlBoolDefaultTrue(tag.raw);
        } else if (tag.local === 'u') {
          const val = findXmlAttr(tag.raw, 'val');
          if (val === null) {
            currentRun.underline = true;
          } else {
            const low = val.trim().toLowerCase();
            currentRun.underline = low !== 'none' && low !== '0' && low !== 'false';
          }
        } else if (tag.local === 'strike' || tag.local === 'dstrike') {
          currentRun.strike = parseOoxmlBoolDefaultTrue(tag.raw);
        } else if (tag.local === 'rFonts') {
          const pick = (k: string) => {
            const v = findXmlAttr(tag.raw, k);
            return v && v.trim() ? v.trim() : null;
          };
          const font = pick('ascii') ?? pick('eastAsia') ?? pick('hAnsi') ?? pick('cs');
          if (font) currentRun.font = font;
        } else if (tag.local === 'latin') {
          const tf = findXmlAttr(tag.raw, 'typeface');
          if (tf && tf.trim() && !tf.trim().startsWith('+')) {
            currentRun.font = tf.trim();
          }
        } else if (tag.local === 'ea') {
          if (currentRun.font === null) {
            const tf = findXmlAttr(tag.raw, 'typeface');
            if (tf && tf.trim() && !tf.trim().startsWith('+')) {
              currentRun.font = tf.trim();
            }
          }
        } else if (tag.local === 'sz') {
          const hp = parsePositiveInt(findXmlAttr(tag.raw, 'val'));
          if (hp !== null) currentRun.sizeTenthsPt = hp * 5;
        } else if (tag.local === 'szCs') {
          if (currentRun.sizeTenthsPt === null) {
            const hp = parsePositiveInt(findXmlAttr(tag.raw, 'val'));
            if (hp !== null) currentRun.sizeTenthsPt = hp * 5;
          }
        } else if (tag.local === 'color') {
          const val = findXmlAttr(tag.raw, 'val');
          if (val !== null) {
            const hex = normalizeOoxmlHexColor(val);
            if (hex) currentRun.color = hex;
          }
        } else if (tag.local === 'srgbClr' && inSolidFill) {
          const val = findXmlAttr(tag.raw, 'val');
          if (val !== null) {
            const hex = normalizeOoxmlHexColor(val);
            if (hex) currentRun.color = hex;
          }
        }
      }
      continue;
    }

    if (!tag.closing && (tag.local === 'tab' || tag.local === 'br' || tag.local === 'cr')) {
      const ch = tag.local === 'tab' ? '\t' : '\n';
      if (inPara) para.buf += ch;
      else push(ch);
      continue;
    }
    if (!tag.closing && tag.local === 't' && !tag.selfClosing) {
      const taken = takeUntilCloseTAt(src, pos);
      pos = taken.nextPos;
      const txt = plainInner(taken.inner);
      if (!txt) continue;
      if (inPara) {
        if (txt.trim().length > 0) {
          para.hasVisibleText = true;
          const runStyle = formatRunStyle(currentRun);
          if (runStyle !== para.activeStyle) {
            if (para.buf.length > 0) {
              const lastCh = para.buf[para.buf.length - 1];
              if (lastCh !== ' ' && lastCh !== '\t' && lastCh !== '\n') {
                para.buf += ' ';
              }
            }
            para.buf += runStyle !== null ? `[Style: ${runStyle}]` : '[/Style]';
            const firstCh = txt[0];
            if (firstCh !== ' ' && firstCh !== '\t' && firstCh !== '\n') {
              para.buf += ' ';
            }
            para.activeStyle = runStyle;
          }
        }
        para.buf += txt;
      } else {
        push(txt);
      }
    }
  }
  return parts.join('');
}

function takeUntilCloseTAt(src: string, start: number): { inner: string; nextPos: number } {
  let i = start;
  while (i + 1 < src.length) {
    const lt = src.indexOf('<', i);
    if (lt < 0) return { inner: src.slice(start), nextPos: src.length };
    if (src.startsWith('<![CDATA[', lt)) {
      const end = src.indexOf(']]>', lt + 9);
      if (end < 0) return { inner: src.slice(start), nextPos: src.length };
      i = end + 3;
      continue;
    }
    if (src.charCodeAt(lt + 1) === 47) {
      const gt = findTagEnd(src, lt);
      if (gt > lt && localName(src.slice(lt + 2, gt)) === 't') {
        return { inner: src.slice(start, lt), nextPos: gt + 1 };
      }
    }
    i = lt + 1;
  }
  return { inner: src.slice(start), nextPos: src.length };
}

export function extractOdfXml(xml: string): string {
  const src = xml.charCodeAt(0) === 0xfeff ? xml.slice(1) : xml;
  const parts: string[] = [];
  let outLen = 0;
  let pos = 0;
  let blockDepth = 0;
  let delDepth = 0;
  let cellDepth = 0;
  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };
  while (pos < src.length && outLen <= MAX_EXTRACTED_CHARS) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) {
      if (blockDepth > 0 && delDepth === 0) push(xmlUnescape(src.slice(pos)));
      break;
    }
    if (lt > pos) {
      if (blockDepth > 0 && delDepth === 0) push(xmlUnescape(src.slice(pos, lt)));
      pos = lt;
    }
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', pos)) {
      const end = src.indexOf(']]>', pos + 9);
      const body = end < 0 ? src.slice(pos + 9) : src.slice(pos + 9, end);
      if (blockDepth > 0 && delDepth === 0) push(body);
      pos = end < 0 ? src.length : end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    if (tag.local === 'deletion' || tag.local === 'tracked-deletion') {
      if (tag.closing) delDepth = Math.max(0, delDepth - 1);
      else if (!tag.selfClosing) delDepth += 1;
      continue;
    }
    if (delDepth > 0) continue;
    if (tag.local === 'table-cell') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        outLen -= trimTrailingSpacesParts(parts);
        push('\t');
      } else if (!tag.selfClosing) cellDepth += 1;
      continue;
    }
    if (tag.closing && tag.local === 'table-row') {
      outLen -= trimTrailingSpacesParts(parts);
      push('\n');
      continue;
    }
    if (!tag.closing && (tag.local === 'p' || tag.local === 'h') && !tag.selfClosing) {
      blockDepth += 1;
      continue;
    }
    if (tag.closing && (tag.local === 'p' || tag.local === 'h')) {
      blockDepth = Math.max(0, blockDepth - 1);
      push(cellDepth > 0 ? ' ' : '\n');
      continue;
    }
    if (!tag.closing && tag.local === 'tab') {
      push('\t');
      continue;
    }
    if (!tag.closing && tag.local === 'line-break') {
      push('\n');
      continue;
    }
    if (!tag.closing && tag.local === 's') {
      const match = /text:c="(\d+)"/.exec(tag.raw) || /c="(\d+)"/.exec(tag.raw);
      const count = Math.min(200, Math.max(1, match ? Number(match[1]) : 1));
      push(' '.repeat(count));
    }
  }
  return parts.join('');
}

// ============================================================================
// Pure-TS OFD (GB/T 33190) & EPUB (ZIP + XML/XHTML) Document Extractors
// ============================================================================

function parentZipDir(entryPath: string): string {
  const slash = entryPath.lastIndexOf('/');
  return slash >= 0 ? entryPath.slice(0, slash) : '';
}

function percentDecodeUriPath(input: string): string {
  if (!input.includes('%')) return input;
  const out: number[] = [];
  const utf8Enc = new TextEncoder();
  let i = 0;
  while (i < input.length) {
    if (input.charCodeAt(i) === 37 && i + 2 < input.length) {
      const hex = input.slice(i + 1, i + 3);
      if (/^[0-9a-fA-F]{2}$/.test(hex)) {
        out.push(Number.parseInt(hex, 16));
        i += 3;
        continue;
      }
    }
    const cp = input.codePointAt(i) ?? 0;
    const ch = String.fromCodePoint(cp);
    const enc = utf8Enc.encode(ch);
    for (let k = 0; k < enc.length; k++) out.push(enc[k]);
    i += ch.length;
  }
  return new TextDecoder('utf-8', { fatal: false }).decode(new Uint8Array(out));
}

function resolveZipMemberPath(baseDir: string, rawRef: string): string {
  const hashIdx = rawRef.indexOf('#');
  const withoutFrag = (hashIdx >= 0 ? rawRef.slice(0, hashIdx) : rawRef).trim();
  const decoded = percentDecodeUriPath(withoutFrag).replace(/\\/g, '/');
  if (!decoded) {
    throw new Error('文档内部引用路径为空 / Empty internal package path reference');
  }
  const combined = decoded.startsWith('/')
    ? decoded.slice(1)
    : baseDir
      ? `${baseDir}/${decoded}`
      : decoded;

  const stack: string[] = [];
  for (const seg of combined.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') {
      if (stack.length === 0) {
        throw new Error(
          `文档内部引用路径包含非法越界跳转 / Document package reference escapes archive root: ${rawRef}`,
        );
      }
      stack.pop();
    } else {
      stack.push(seg);
    }
  }
  if (stack.length === 0) {
    throw new Error(`文档内部引用路径无效 / Invalid internal package reference: ${rawRef}`);
  }
  return stack.join('/');
}

function decodeXmlBytesSmart(bytes: Uint8Array): string {
  if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    return getCachedDecoder('utf-16le').decode(bytes.subarray(2));
  }
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return UTF16BE_DECODER.decode(bytes.subarray(2));
  }
  const headAscii = LATIN1_DECODER.decode(bytes.subarray(0, Math.min(bytes.length, 256))).toLowerCase();
  if (headAscii.includes('gbk') || headAscii.includes('gb2312') || headAscii.includes('gb18030')) {
    return getCachedDecoder('gb18030').decode(bytes);
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return getCachedDecoder('gb18030').decode(bytes);
  }
}

function findXmlAttrCI(tagRaw: string, localKey: string): string | null {
  const wantLower = localKey.toLowerCase();
  const len = tagRaw.length;
  let i = 0;
  while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
  if (i < len && tagRaw.charCodeAt(i) === 47) return null;
  while (i < len && tagRaw.charCodeAt(i) > 32 && tagRaw.charCodeAt(i) !== 47) i++;

  while (i < len) {
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len || tagRaw.charCodeAt(i) === 47) break;
    const nameStart = i;
    while (
      i < len &&
      tagRaw.charCodeAt(i) !== 61 &&
      tagRaw.charCodeAt(i) > 32 &&
      tagRaw.charCodeAt(i) !== 47
    ) {
      i++;
    }
    const nameEnd = i;
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len || tagRaw.charCodeAt(i) !== 61) continue;
    i++;
    while (i < len && tagRaw.charCodeAt(i) <= 32) i++;
    if (i >= len) break;
    const quote = tagRaw.charCodeAt(i);
    if (quote !== 34 && quote !== 39) {
      while (i < len && tagRaw.charCodeAt(i) > 32 && tagRaw.charCodeAt(i) !== 47) i++;
      continue;
    }
    i++;
    const valStart = i;
    while (i < len && tagRaw.charCodeAt(i) !== quote) i++;
    const valEnd = i;
    if (i < len && tagRaw.charCodeAt(i) === quote) i++;

    const attrName = tagRaw.slice(nameStart, nameEnd);
    const colon = attrName.lastIndexOf(':');
    const attrLocal = (colon >= 0 ? attrName.slice(colon + 1) : attrName).toLowerCase();
    if (attrLocal === wantLower) {
      return xmlUnescape(tagRaw.slice(valStart, valEnd));
    }
  }
  return null;
}

function takeUntilCloseLocalCI(
  src: string,
  start: number,
  wantLocal: string,
): { inner: string; nextPos: number } {
  const wantLower = wantLocal.toLowerCase();
  let i = start;
  while (i + 1 < src.length) {
    const lt = src.indexOf('<', i);
    if (lt < 0) return { inner: src.slice(start), nextPos: src.length };
    if (src.startsWith('<![CDATA[', lt)) {
      const end = src.indexOf(']]>', lt + 9);
      if (end < 0) return { inner: src.slice(start), nextPos: src.length };
      i = end + 3;
      continue;
    }
    if (src.startsWith('<!--', lt)) {
      const end = src.indexOf('-->', lt + 4);
      if (end < 0) return { inner: src.slice(start), nextPos: src.length };
      i = end + 3;
      continue;
    }
    if (src.charCodeAt(lt + 1) === 47) {
      const gt = findTagEnd(src, lt);
      if (gt > lt && localName(src.slice(lt + 2, gt)).toLowerCase() === wantLower) {
        return { inner: src.slice(start, lt), nextPos: gt + 1 };
      }
    }
    i = lt + 1;
  }
  return { inner: src.slice(start), nextPos: src.length };
}

function parseOfdDocRoots(ofdXml: string): string[] {
  const src = ofdXml.charCodeAt(0) === 0xfeff ? ofdXml.slice(1) : ofdXml;
  const roots: string[] = [];
  let pos = 0;
  while (pos < src.length) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    if (!tag.closing && !tag.selfClosing && tag.local.toLowerCase() === 'docroot') {
      const taken = takeUntilCloseLocalCI(src, pos, 'DocRoot');
      pos = taken.nextPos;
      const val = plainInner(taken.inner).trim();
      if (val) roots.push(val);
    }
  }
  return roots;
}

function parseOfdPageLocations(docXml: string): string[] {
  const src = docXml.charCodeAt(0) === 0xfeff ? docXml.slice(1) : docXml;
  const pages: string[] = [];
  const fallbackPages: string[] = [];
  let inPagesBlock = false;
  let sawPagesBlock = false;
  let pos = 0;

  while (pos < src.length) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    const low = tag.local.toLowerCase();
    if (low === 'pages') {
      if (tag.closing) inPagesBlock = false;
      else if (!tag.selfClosing) {
        inPagesBlock = true;
        sawPagesBlock = true;
      }
      continue;
    }
    if (!tag.closing && low === 'page') {
      const loc = findXmlAttrCI(tag.raw, 'BaseLoc')?.trim();
      if (loc) {
        if (inPagesBlock) pages.push(loc);
        else fallbackPages.push(loc);
        if (pages.length >= MAX_OFD_PAGES) break;
      }
    }
  }
  return sawPagesBlock || pages.length > 0 ? pages : fallbackPages;
}

export function extractOfdPageText(contentXml: string): string {
  const src = contentXml.charCodeAt(0) === 0xfeff ? contentXml.slice(1) : contentXml;
  const parts: string[] = [];
  let outLen = 0;
  let pos = 0;
  let inTextObject = false;
  let lastY: number | null = null;
  let wroteInObject = false;

  const endsWithNewline = (): boolean =>
    parts.length > 0 && parts[parts.length - 1].endsWith('\n');
  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };

  while (pos < src.length && outLen < MAX_EXTRACTED_CHARS) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', pos)) {
      const end = src.indexOf(']]>', pos + 9);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    const low = tag.local.toLowerCase();

    if (low === 'textobject') {
      if (tag.closing) {
        if (wroteInObject && !endsWithNewline()) push('\n');
        inTextObject = false;
        lastY = null;
        wroteInObject = false;
      } else if (!tag.selfClosing) {
        if (outLen > 0 && !endsWithNewline()) push('\n');
        inTextObject = true;
        lastY = null;
        wroteInObject = false;
      }
      continue;
    }
    if (!tag.closing && !tag.selfClosing && low === 'textcode') {
      const yAttr = findXmlAttrCI(tag.raw, 'Y');
      const curY = yAttr != null && yAttr.trim() !== '' ? Number(yAttr.trim()) : null;
      const validY = curY !== null && Number.isFinite(curY) ? curY : null;
      const taken = takeUntilCloseLocalCI(src, pos, 'TextCode');
      pos = taken.nextPos;
      const text = plainInner(taken.inner);
      if (!text) continue;
      if (inTextObject) {
        if (wroteInObject && lastY !== null && validY !== null && Math.abs(validY - lastY) > 1.5) {
          if (!endsWithNewline()) push('\n');
        }
        push(text);
        wroteInObject = true;
        if (validY !== null) lastY = validY;
      } else {
        if (outLen > 0 && !endsWithNewline()) push('\n');
        push(text);
        push('\n');
      }
    }
  }

  return normalizeExtracted(parts.join(''));
}

function ofdPageNumericSortKey(entryPath: string): [string, number, string] {
  const lower = entryPath.toLowerCase();
  const segs = lower.split('/');
  let num = Number.MAX_SAFE_INTEGER;
  for (const seg of segs) {
    const m = /^page_?(\d+)$/.exec(seg);
    if (m) {
      num = Number.parseInt(m[1], 10);
      break;
    }
  }
  return [segs[0] ?? '', num, lower];
}

/**
 * Extracts structured page-by-page text from an OFD (GB/T 33190) ZIP+XML document.
 */
export async function extractOfdPackage(bytes: Uint8Array): Promise<string> {
  const index = parseZipIndex(bytes);
  if (index.entries.length > MAX_DOC_ZIP_ENTRIES) {
    throw new Error(
      `文档压缩包条目数超过安全上限 ${MAX_DOC_ZIP_ENTRIES} / Document package has too many entries`,
    );
  }
  let totalXmlBytes = 0;

  const entryByLower = new Map<string, string>();
  for (const e of index.entries) {
    if (e.isDir) continue;
    const norm = e.relPath.replace(/\\/g, '/');
    const key = norm.toLowerCase();
    if (!entryByLower.has(key)) entryByLower.set(key, e.relPath);
  }

  const readEntryBytes = async (rel: string): Promise<Uint8Array | null> => {
    const orig = entryByLower.get(rel.replace(/\\/g, '/').toLowerCase());
    if (!orig) return null;
    const raw = await extractZipEntry(index, orig);
    totalXmlBytes += raw.byteLength;
    if (totalXmlBytes > MAX_DOC_DECOMPRESSED_BYTES) {
      throw new Error(
        `文档 XML 解压体积超出安全上限 (48 MB) / Document XML decompressed size exceeds safety limit (48 MB): ${rel}`,
      );
    }
    return raw;
  };

  let pagePaths: string[] = [];
  const ofdBytes = await readEntryBytes('OFD.xml');
  if (ofdBytes) {
    const ofdXml = decodeXmlBytesSmart(ofdBytes);
    const docRoots = parseOfdDocRoots(ofdXml);
    for (const docRoot of docRoots) {
      const resolvedDoc = resolveZipMemberPath('', docRoot);
      const docDir = parentZipDir(resolvedDoc);
      const docBytes = await readEntryBytes(resolvedDoc);
      if (!docBytes) continue;
      const docXml = decodeXmlBytesSmart(docBytes);
      const locs = parseOfdPageLocations(docXml);
      for (const loc of locs) {
        const candidate = resolveZipMemberPath(docDir, loc);
        pagePaths.push(candidate);
        if (pagePaths.length >= MAX_OFD_PAGES) break;
      }
      if (pagePaths.length >= MAX_OFD_PAGES) break;
    }
  }

  if (pagePaths.length === 0) {
    const discovered: string[] = [];
    for (const e of index.entries) {
      if (e.isDir) continue;
      const norm = e.relPath.replace(/\\/g, '/');
      const low = norm.toLowerCase();
      if (low.endsWith('/content.xml') && low.includes('page')) {
        discovered.push(norm);
      }
    }
    discovered.sort((a, b) => {
      const ka = ofdPageNumericSortKey(a);
      const kb = ofdPageNumericSortKey(b);
      if (ka[0] !== kb[0]) return ka[0] < kb[0] ? -1 : 1;
      if (ka[1] !== kb[1]) return ka[1] - kb[1];
      return ka[2] < kb[2] ? -1 : ka[2] > kb[2] ? 1 : 0;
    });
    pagePaths = discovered.slice(0, MAX_OFD_PAGES);
  }

  if (pagePaths.length === 0) {
    throw new Error(
      'OFD 压缩包中缺少有效的 OFD.xml 或页面内容 / OFD package is missing valid OFD.xml or page content',
    );
  }

  const pageBlocks: string[] = [];
  let totalChars = 0;
  let foundAnyPage = false;

  for (let idx = 0; idx < pagePaths.length; idx++) {
    const pBytes = await readEntryBytes(pagePaths[idx]);
    if (!pBytes) continue;
    foundAnyPage = true;
    const xml = decodeXmlBytesSmart(pBytes);
    const pageText = extractOfdPageText(xml);
    const header = `--- Page ${idx + 1} ---`;
    const block = pageText ? `${header}\n${pageText}` : header;
    pageBlocks.push(block);
    totalChars += block.length + 2;
    if (totalChars > MAX_EXTRACTED_CHARS) break;
  }

  if (!foundAnyPage) {
    throw new Error(
      'OFD 页面引用的 Content.xml 不存在 / Referenced OFD page Content.xml entries are missing',
    );
  }

  return pageBlocks.join('\n\n');
}

const EPUB_HTML_NAMED_ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
  ensp: ' ',
  emsp: ' ',
  thinsp: ' ',
  mdash: '\u2014',
  ndash: '\u2013',
  hellip: '\u2026',
  lsquo: '\u2018',
  rsquo: '\u2019',
  ldquo: '\u201c',
  rdquo: '\u201d',
  laquo: '\u00ab',
  raquo: '\u00bb',
  copy: '\u00a9',
  reg: '\u00ae',
  trade: '\u2122',
  bull: '\u2022',
  middot: '\u00b7',
  times: '\u00d7',
  divide: '\u00f7',
  deg: '\u00b0',
  plusmn: '\u00b1',
  euro: '\u20ac',
  pound: '\u00a3',
  yen: '\u00a5',
  cent: '\u00a2',
};

function htmlUnescapeDoc(input: string): string {
  if (!input.includes('&')) return input;
  return input.replace(/&(#x[0-9a-fA-F]+|#\d+|[a-zA-Z][a-zA-Z0-9]+);/g, (all, ent: string) => {
    if (ent[0] === '#') {
      const code =
        ent[1] === 'x' || ent[1] === 'X'
          ? Number.parseInt(ent.slice(2), 16)
          : Number.parseInt(ent.slice(1), 10);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff
        ? String.fromCodePoint(code)
        : all;
    }
    const mapped = EPUB_HTML_NAMED_ENTITIES[ent.toLowerCase()];
    return mapped !== undefined ? mapped : all;
  });
}

function parseEpubContainerRootfile(containerXml: string): string | null {
  const src = containerXml.charCodeAt(0) === 0xfeff ? containerXml.slice(1) : containerXml;
  let pos = 0;
  while (pos < src.length) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    if (!tag.closing && tag.local.toLowerCase() === 'rootfile') {
      const fullPath = findXmlAttrCI(tag.raw, 'full-path')?.trim();
      if (fullPath) return fullPath;
    }
  }
  return null;
}

function isEpubReadableMediaType(mediaType: string, href: string): boolean {
  const mt = mediaType.trim().toLowerCase();
  if (
    mt === 'application/xhtml+xml' ||
    mt === 'text/html' ||
    mt === 'application/x-dtbook+xml' ||
    mt === 'text/xml'
  ) {
    return true;
  }
  if (!mt) {
    const hashIdx = href.indexOf('#');
    const clean = (hashIdx >= 0 ? href.slice(0, hashIdx) : href).toLowerCase();
    return (
      clean.endsWith('.xhtml') ||
      clean.endsWith('.html') ||
      clean.endsWith('.htm') ||
      clean.endsWith('.xml')
    );
  }
  return false;
}

function parseEpubOpfChapterHrefs(opfXml: string): string[] {
  const src = opfXml.charCodeAt(0) === 0xfeff ? opfXml.slice(1) : opfXml;
  const manifest = new Map<string, { href: string; mediaType: string }>();
  const manifestOrder: Array<{ href: string; mediaType: string }> = [];
  const spineIds: string[] = [];
  let inManifest = false;
  let inSpine = false;
  let pos = 0;

  while (pos < src.length) {
    const lt = src.indexOf('<', pos);
    if (lt < 0) break;
    pos = lt;
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    const low = tag.local.toLowerCase();
    if (low === 'manifest') {
      if (tag.closing) inManifest = false;
      else if (!tag.selfClosing) inManifest = true;
      continue;
    }
    if (low === 'spine') {
      if (tag.closing) inSpine = false;
      else if (!tag.selfClosing) inSpine = true;
      continue;
    }
    if (inManifest && !tag.closing && low === 'item') {
      const id = findXmlAttrCI(tag.raw, 'id')?.trim() ?? '';
      const href = findXmlAttrCI(tag.raw, 'href')?.trim() ?? '';
      const mediaType = findXmlAttrCI(tag.raw, 'media-type')?.trim() ?? '';
      if (id && href) {
        manifestOrder.push({ href, mediaType });
        manifest.set(id, { href, mediaType });
      }
      continue;
    }
    if (inSpine && !tag.closing && low === 'itemref') {
      const idref = findXmlAttrCI(tag.raw, 'idref')?.trim() ?? '';
      if (idref && spineIds.length < MAX_EPUB_SPINE_ITEMS) {
        spineIds.push(idref);
      }
    }
  }

  const hrefs: string[] = [];
  const seen = new Set<string>();
  const addIfReadable = (href: string, mediaType: string) => {
    if (!isEpubReadableMediaType(mediaType, href)) return;
    const hashIdx = href.indexOf('#');
    const dedupKey = hashIdx >= 0 ? href.slice(0, hashIdx) : href;
    if (seen.has(dedupKey)) return;
    seen.add(dedupKey);
    hrefs.push(href);
  };

  if (spineIds.length > 0) {
    for (const idref of spineIds) {
      const item = manifest.get(idref);
      if (item) addIfReadable(item.href, item.mediaType);
    }
  } else {
    for (const item of manifestOrder) {
      addIfReadable(item.href, item.mediaType);
      if (hrefs.length >= MAX_EPUB_SPINE_ITEMS) break;
    }
  }
  return hrefs;
}

export function extractXhtmlChapterText(html: string): string {
  const src = html.charCodeAt(0) === 0xfeff ? html.slice(1) : html;
  const parts: string[] = [];
  let outLen = 0;
  let pos = 0;
  let skipDepth = 0;
  let preDepth = 0;
  let cellDepth = 0;

  const lastChar = (): string => {
    if (parts.length === 0) return '';
    const s = parts[parts.length - 1];
    return s.length > 0 ? s[s.length - 1] : '';
  };
  const endsWithDoubleNl = (): boolean => {
    let seen = 0;
    for (let i = parts.length - 1; i >= 0 && seen < 2; i--) {
      const p = parts[i];
      for (let k = p.length - 1; k >= 0 && seen < 2; k--) {
        if (p[k] === '\n') seen++;
        else return false;
      }
    }
    return seen >= 2;
  };
  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };
  const pushCollapsed = (text: string, preserveWs: boolean) => {
    if (!text) return;
    if (preserveWs) {
      push(text);
      return;
    }
    let chunk = '';
    let pendingSpace = false;
    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r' || ch === '\f') {
        pendingSpace = true;
        continue;
      }
      if (pendingSpace) {
        const prev = chunk.length > 0 ? chunk[chunk.length - 1] : lastChar();
        if (prev && prev !== '\n' && prev !== '\t' && prev !== ' ') {
          chunk += ' ';
        }
        pendingSpace = false;
      }
      chunk += ch;
    }
    if (pendingSpace) {
      const prev = chunk.length > 0 ? chunk[chunk.length - 1] : lastChar();
      if (prev && prev !== '\n' && prev !== '\t' && prev !== ' ') {
        chunk += ' ';
      }
    }
    push(chunk);
  };
  const ensureLineBreak = (dbl: boolean) => {
    outLen -= trimTrailingSpacesParts(parts);
    if (outLen === 0) return;
    if (dbl) {
      if (!endsWithDoubleNl()) {
        if (lastChar() !== '\n') push('\n');
        push('\n');
      }
    } else if (lastChar() !== '\n') {
      push('\n');
    }
  };

  while (pos < src.length && outLen < MAX_EXTRACTED_CHARS) {
    if (src.startsWith('<!--', pos)) {
      const end = src.indexOf('-->', pos + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', pos)) {
      const end = src.indexOf(']]>', pos + 9);
      const inner = end < 0 ? src.slice(pos + 9) : src.slice(pos + 9, end);
      if (skipDepth === 0) pushCollapsed(inner, preDepth > 0);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.charCodeAt(pos) !== 60) {
      const lt = src.indexOf('<', pos);
      const chunk = lt < 0 ? src.slice(pos) : src.slice(pos, lt);
      if (skipDepth === 0) {
        pushCollapsed(htmlUnescapeDoc(chunk), preDepth > 0);
      }
      if (lt < 0) break;
      pos = lt;
      continue;
    }
    const gt = findTagEnd(src, pos);
    if (gt < 0) break;
    const rawTag = src.slice(pos + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    const low = tag.local.toLowerCase();

    if (low === 'head' || low === 'script' || low === 'style' || low === 'noscript' || low === 'title') {
      if (tag.closing) skipDepth = Math.max(0, skipDepth - 1);
      else if (!tag.selfClosing) skipDepth += 1;
      continue;
    }
    if (skipDepth > 0) continue;

    if (low === 'pre') {
      if (tag.closing) {
        preDepth = Math.max(0, preDepth - 1);
        ensureLineBreak(true);
      } else if (!tag.selfClosing) {
        ensureLineBreak(true);
        preDepth += 1;
      }
    } else if (low === 'h1' || low === 'h2' || low === 'h3' || low === 'h4' || low === 'h5' || low === 'h6') {
      if (tag.closing || !tag.selfClosing) ensureLineBreak(true);
    } else if (
      low === 'p' ||
      low === 'div' ||
      low === 'section' ||
      low === 'article' ||
      low === 'blockquote' ||
      low === 'header' ||
      low === 'footer' ||
      low === 'aside' ||
      low === 'dt' ||
      low === 'dd' ||
      low === 'figcaption' ||
      low === 'caption' ||
      low === 'ul' ||
      low === 'ol' ||
      low === 'dl' ||
      low === 'table'
    ) {
      if (cellDepth === 0) {
        if (tag.closing) ensureLineBreak(low === 'p' || low === 'blockquote');
        else if (!tag.selfClosing) ensureLineBreak(false);
      } else if (tag.closing) {
        outLen -= trimTrailingSpacesParts(parts);
        const lc = lastChar();
        if (lc && lc !== '\t' && lc !== '\n' && lc !== ' ') push(' ');
      }
    } else if (low === 'li') {
      if (tag.closing) ensureLineBreak(false);
      else if (!tag.selfClosing) {
        ensureLineBreak(false);
        push('- ');
      }
    } else if (low === 'td' || low === 'th') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        outLen -= trimTrailingSpacesParts(parts);
        push('\t');
      } else if (!tag.selfClosing) {
        cellDepth += 1;
      }
    } else if (low === 'tr') {
      if (tag.closing) {
        outLen -= trimTrailingSpacesParts(parts);
        if (lastChar() === '\t') {
          const last = parts[parts.length - 1];
          if (last.length === 1) parts.pop();
          else parts[parts.length - 1] = last.slice(0, -1);
          outLen -= 1;
        }
        ensureLineBreak(false);
      }
    } else if (low === 'br') {
      outLen -= trimTrailingSpacesParts(parts);
      push('\n');
    } else if (low === 'hr') {
      ensureLineBreak(false);
      push('---\n');
    }
  }

  return normalizeExtracted(parts.join(''));
}

/**
 * Extracts readable chapter text in `<spine>` reading order from an EPUB (ZIP+XML) e-book.
 */
export async function extractEpubPackage(bytes: Uint8Array): Promise<string> {
  const index = parseZipIndex(bytes);
  if (index.entries.length > MAX_DOC_ZIP_ENTRIES) {
    throw new Error(
      `文档压缩包条目数超过安全上限 ${MAX_DOC_ZIP_ENTRIES} / Document package has too many entries`,
    );
  }
  let totalXmlBytes = 0;

  const entryByLower = new Map<string, string>();
  for (const e of index.entries) {
    if (e.isDir) continue;
    const norm = e.relPath.replace(/\\/g, '/');
    const key = norm.toLowerCase();
    if (!entryByLower.has(key)) entryByLower.set(key, e.relPath);
  }

  const readEntryBytes = async (rel: string): Promise<Uint8Array | null> => {
    const orig = entryByLower.get(rel.replace(/\\/g, '/').toLowerCase());
    if (!orig) return null;
    const raw = await extractZipEntry(index, orig);
    totalXmlBytes += raw.byteLength;
    if (totalXmlBytes > MAX_DOC_DECOMPRESSED_BYTES) {
      throw new Error(
        `文档 XML 解压体积超出安全上限 (48 MB) / Document XML decompressed size exceeds safety limit (48 MB): ${rel}`,
      );
    }
    return raw;
  };

  let opfPath: string | null = null;
  const containerBytes = await readEntryBytes('META-INF/container.xml');
  if (containerBytes) {
    const containerXml = decodeXmlBytesSmart(containerBytes);
    const fullPath = parseEpubContainerRootfile(containerXml);
    if (fullPath) {
      opfPath = resolveZipMemberPath('', fullPath);
    }
  }

  if (!opfPath) {
    const candidates = index.entries
      .filter((e) => !e.isDir && e.relPath.replace(/\\/g, '/').toLowerCase().endsWith('.opf'))
      .map((e) => e.relPath.replace(/\\/g, '/'))
      .sort();
    opfPath = candidates[0] ?? null;
  }

  if (!opfPath) {
    throw new Error(
      'EPUB 压缩包中缺少 META-INF/container.xml 或 .opf 清单 / EPUB package is missing META-INF/container.xml or root .opf manifest',
    );
  }

  const opfBytes = await readEntryBytes(opfPath);
  if (!opfBytes) {
    throw new Error(
      `EPUB 压缩包中缺少根清单文件 ${opfPath} / EPUB package is missing root manifest ${opfPath}`,
    );
  }

  const opfDir = parentZipDir(opfPath);
  const opfXml = decodeXmlBytesSmart(opfBytes);
  const chapterHrefs = parseEpubOpfChapterHrefs(opfXml);
  if (chapterHrefs.length === 0) {
    throw new Error(
      'EPUB 清单中未找到可读章节 / EPUB manifest contains no readable chapters',
    );
  }

  const chapters: string[] = [];
  let totalChars = 0;
  for (const href of chapterHrefs) {
    const resolved = resolveZipMemberPath(opfDir, href);
    const chBytes = await readEntryBytes(resolved);
    if (!chBytes) continue;
    const html = decodeXmlBytesSmart(chBytes);
    const text = extractXhtmlChapterText(html);
    if (text) {
      chapters.push(text);
      totalChars += text.length;
      if (totalChars > MAX_EXTRACTED_CHARS) break;
    }
  }

  if (chapters.length === 0) {
    throw new Error(
      'EPUB 章节中没有可提取的正文文本 / EPUB chapters contain no extractable body text',
    );
  }

  if (chapters.length === 1) {
    return chapters[0];
  }

  return chapters.map((ch, idx) => `--- Chapter ${idx + 1} ---\n${ch}`).join('\n\n');
}

// Note: 'field' is intentionally NOT skipped so visible text inside {\fldrslt ...}
// (hyperlinks, dates, page numbers) is preserved while {\fldinst ...} / {\*\fldinst ...} is skipped.
const RTF_SKIP = new Set([
  'fonttbl',
  'colortbl',
  'stylesheet',
  'info',
  'pict',
  'object',
  'objdata',
  'datastore',
  'themedata',
  'latentstyles',
  'listtable',
  'listoverridetable',
  'revtbl',
  'xmlnstbl',
  'colorschememapping',
  'wgrffmtfilter',
  'pnseclvl',
  'fldinst',
  'generator',
  'header',
  'footer',
  'headerf',
  'headerl',
  'headerr',
  'footerf',
  'footerl',
  'footerr',
  'footnote',
  'nonshppict',
  'shppict',
]);

function isAsciiLetter(n: number): boolean {
  return (n >= 65 && n <= 90) || (n >= 97 && n <= 122);
}

function rtfCodepage(data: Uint8Array): string {
  const head = new TextDecoder('latin1').decode(data.subarray(0, Math.min(data.length, 4096)));
  const match = /\\ansicpg(\d+)/.exec(head);
  const n = match ? Number(match[1]) : 1252;
  if (n === 936 || n === 54936) return 'gb18030';
  if (n === 950) return 'big5';
  if (n === 932) return 'shift_jis';
  if (n === 949) return 'euc-kr';
  if (n === 65001) return 'utf-8';
  return 'windows-1252';
}

function decodeBytes(bytes: number[], label: string): string {
  if (bytes.length === 0) return '';
  return getCachedDecoder(label).decode(new Uint8Array(bytes));
}

function asciiSlice(data: Uint8Array, start: number, end: number): string {
  let s = '';
  for (let k = start; k < end; k++) s += String.fromCharCode(data[k]);
  return s;
}

function hexNibble(b: number): number {
  if (b >= 48 && b <= 57) return b - 48;
  if (b >= 65 && b <= 70) return b - 55;
  if (b >= 97 && b <= 102) return b - 87;
  return -1;
}

/**
 * Skips `uc` ANSI fallback characters emitted after an RTF `\uN` control word.
 * Counts `\'xx` (4 bytes), escaped symbols `\\`/`\{`/`\}`/`\~`/`\-`/`\_` (2 bytes),
 * and control words as 1 fallback character each, stopping before `{` or `}`.
 */
export function skipRtfFallbackChars(bytes: Uint8Array, pos: number, uc: number): number {
  let i = pos;
  let skipped = 0;
  while (skipped < uc && i < bytes.length) {
    const b = bytes[i];
    if (b === 0x0d || b === 0x0a) {
      i += 1;
      continue;
    }
    if (b === 0x7b || b === 0x7d) {
      break;
    }
    if (b === 0x5c) {
      if (i + 1 >= bytes.length) {
        i = bytes.length;
        break;
      }
      const next = bytes[i + 1];
      if (next === 0x27) {
        // \'xx hex escape = 1 fallback char (4 bytes)
        i = Math.min(bytes.length, i + 4);
        skipped += 1;
        continue;
      }
      if (
        next === 0x5c ||
        next === 0x7b ||
        next === 0x7d ||
        next === 0x7e ||
        next === 0x2d ||
        next === 0x5f
      ) {
        // Escaped symbol = 1 fallback char (2 bytes)
        i += 2;
        skipped += 1;
        continue;
      }
      if (isAsciiLetter(next)) {
        // Control word \word[-digits][ ] = 1 fallback char
        let j = i + 1;
        while (j < bytes.length && isAsciiLetter(bytes[j])) j += 1;
        if (j < bytes.length && bytes[j] === 0x2d) j += 1;
        while (j < bytes.length && bytes[j] >= 0x30 && bytes[j] <= 0x39) j += 1;
        if (j < bytes.length && bytes[j] === 0x20) j += 1;
        i = j;
        skipped += 1;
        continue;
      }
      i += 2;
      skipped += 1;
      continue;
    }
    i += 1;
    skipped += 1;
  }
  return i;
}

interface RtfState {
  uc: number;
  pending: number[];
  pendingHighSurrogate: number | null;
}

export function extractRtf(data: Uint8Array): string {
  return extractRtfText(data);
}

export function extractRtfText(data: Uint8Array): string {
  if (data.length < 5 || data[0] !== 0x7b || data[1] !== 0x5c) {
    throw new Error('不是有效的 RTF / Not a valid RTF document');
  }
  const cp = rtfCodepage(data);
  let out = '';
  const state: RtfState = {
    uc: 1,
    pending: [],
    pendingHighSurrogate: null,
  };
  const stack: Array<{ skip: boolean; uc: number }> = [];
  let skipping = false;
  const flush = () => {
    if (state.pending.length === 0) return;
    out += decodeBytes(state.pending, cp);
    state.pending.length = 0;
  };
  let i = 0;
  while (i < data.length && out.length <= MAX_EXTRACTED_CHARS) {
    const b = data[i];
    if (b === 0x5c) {
      i = consumeRtfControl(data, i, skipping, state, flush, (ch) => {
        out += ch;
      });
      continue;
    }
    if (b === 0x7b) {
      state.pendingHighSurrogate = null;
      stack.push({ skip: skipping, uc: state.uc });
      i += 1;
      if (peekSkipGroup(data, i)) skipping = true;
      continue;
    }
    if (b === 0x7d) {
      state.pendingHighSurrogate = null;
      const prev = stack.pop();
      if (prev) {
        skipping = prev.skip;
        state.uc = prev.uc;
      }
      i += 1;
      continue;
    }
    if (b === 0x0d || b === 0x0a) {
      i += 1;
      continue;
    }
    if (!skipping) {
      state.pendingHighSurrogate = null;
      state.pending.push(b);
    }
    i += 1;
  }
  state.pendingHighSurrogate = null;
  flush();
  return out;
}

function peekSkipGroup(data: Uint8Array, index: number): boolean {
  let i = index;
  while (i < data.length && (data[i] === 32 || data[i] === 13 || data[i] === 10 || data[i] === 9)) i += 1;
  if (i >= data.length || data[i] !== 0x5c) return false;
  i += 1;
  if (i < data.length && data[i] === 0x2a) return true;
  const start = i;
  while (i < data.length && isAsciiLetter(data[i])) i += 1;
  const word = asciiSlice(data, start, i);
  return RTF_SKIP.has(word);
}

function consumeRtfControl(
  data: Uint8Array,
  index: number,
  skipping: boolean,
  state: RtfState,
  flush: () => void,
  pushChar: (ch: string) => void,
): number {
  let j = index + 1;
  if (j >= data.length) return data.length;
  const sym = data[j];
  if (sym === 0x27) {
    if (j + 2 >= data.length) return data.length;
    if (!skipping) {
      state.pendingHighSurrogate = null;
      const hi = hexNibble(data[j + 1]);
      const lo = hexNibble(data[j + 2]);
      if (hi >= 0 && lo >= 0) state.pending.push((hi << 4) | lo);
    }
    return j + 3;
  }
  if (!isAsciiLetter(sym)) {
    if (!skipping) {
      state.pendingHighSurrogate = null;
      if (sym === 0x5c || sym === 0x7b || sym === 0x7d) state.pending.push(sym);
      else if (sym === 0x7e) {
        flush();
        pushChar('\u00a0');
      } else if (sym === 0x2d || sym === 0x5f) {
        flush();
        pushChar('-');
      }
    }
    return j + 1;
  }
  const start = j;
  while (j < data.length && isAsciiLetter(data[j])) j += 1;
  const word = asciiSlice(data, start, j);
  let negative = false;
  if (j < data.length && data[j] === 0x2d) {
    negative = true;
    j += 1;
  }
  const numStart = j;
  let number = 0;
  while (j < data.length && data[j] >= 48 && data[j] <= 57) {
    number = number * 10 + (data[j] - 48);
    j += 1;
  }
  const hasNum = negative || j > numStart;
  if (negative) number = -number;
  if (j < data.length && data[j] === 32) j += 1;
  if (word === 'bin') {
    const n = Math.max(0, number);
    return Math.min(data.length, j + n);
  }
  if (word === 'uc' && hasNum) {
    state.uc = Math.max(0, number);
    return j;
  }
  if (skipping) return j;
  if (word === 'par' || word === 'line' || word === 'row') {
    state.pendingHighSurrogate = null;
    flush();
    pushChar('\n');
  } else if (word === 'tab') {
    state.pendingHighSurrogate = null;
    flush();
    pushChar('\t');
  } else if (word === 'u' && hasNum) {
    flush();
    const code = number < 0 ? number + 65536 : number;
    if (code >= 0xd800 && code <= 0xdbff) {
      // High UTF-16 surrogate: buffer until paired with the following low surrogate.
      state.pendingHighSurrogate = code;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      if (state.pendingHighSurrogate !== null) {
        const hi = state.pendingHighSurrogate;
        state.pendingHighSurrogate = null;
        const cp = 0x10000 + ((hi - 0xd800) << 10) + (code - 0xdc00);
        pushChar(String.fromCodePoint(cp));
      }
      // Unpaired low surrogates are ignored cleanly.
    } else {
      state.pendingHighSurrogate = null;
      if (code >= 0 && code <= 0x10ffff) {
        pushChar(String.fromCodePoint(code));
      }
    }
    return skipRtfFallbackChars(data, j, state.uc);
  }
  return j;
}

// ---------- PDF Text Layer Extractor (Uncompressed + FlateDecode + ToUnicode CMap) ----------

class PdfDecompressionLimitError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'PdfDecompressionLimitError';
  }
}

interface PdfCodeSpaceRange {
  lo: number;
  hi: number;
  byteLen: number;
}

interface PdfBfRange {
  lo: number;
  hi: number;
  byteLen: number;
  baseUnits: number[];
}

export interface PdfToUnicodeCMap {
  codespaces: PdfCodeSpaceRange[];
  codeLengths: number[];
  bfChars: Map<number, Map<number, string>>; // byteLen -> (code -> unicode)
  bfRanges: PdfBfRange[];
  entryCount: number;
}

function createEmptyCMap(): PdfToUnicodeCMap {
  return {
    codespaces: [],
    codeLengths: [],
    bfChars: new Map(),
    bfRanges: [],
    entryCount: 0,
  };
}

function hexToBytes(hex: string): Uint8Array {
  let clean = hex.replace(/\s+/g, '');
  if (clean.length === 0) return new Uint8Array();
  if (clean.length % 2 !== 0) clean += '0';
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i++) {
    const byte = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
    out[i] = Number.isFinite(byte) ? byte : 0;
  }
  return out;
}

function hexToUint(hex: string): { value: number; byteLen: number } | null {
  const clean = hex.replace(/\s+/g, '');
  if (!clean || clean.length > 8 || clean.length % 2 !== 0) return null;
  const value = Number.parseInt(clean, 16);
  if (!Number.isFinite(value)) return null;
  return { value, byteLen: clean.length / 2 };
}

function decodeUtf16BeHex(hex: string): string {
  const bytes = hexToBytes(hex);
  if (bytes.length === 0) return '';
  if (bytes.length === 1) {
    return String.fromCharCode(bytes[0]);
  }
  const units: number[] = [];
  for (let i = 0; i + 1 < bytes.length; i += 2) {
    units.push((bytes[i] << 8) | bytes[i + 1]);
  }
  return utf16UnitsToString(units);
}

function utf16UnitsToString(units: number[]): string {
  let out = '';
  for (let i = 0; i < units.length; i++) {
    const u = units[i];
    if (u >= 0xd800 && u <= 0xdbff && i + 1 < units.length) {
      const lo = units[i + 1];
      if (lo >= 0xdc00 && lo <= 0xdfff) {
        const cp = 0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00);
        out += String.fromCodePoint(cp);
        i += 1;
        continue;
      }
    }
    if (u >= 0xd800 && u <= 0xdfff) continue;
    if (u !== 0) out += String.fromCharCode(u);
  }
  return out;
}

function hexToUtf16Units(hex: string): number[] {
  const bytes = hexToBytes(hex);
  if (bytes.length === 0) return [];
  if (bytes.length === 1) return [bytes[0]];
  const units: number[] = [];
  for (let i = 0; i + 1 < bytes.length; i += 2) {
    units.push((bytes[i] << 8) | bytes[i + 1]);
  }
  return units;
}

function recordCMapCodeLength(cmap: PdfToUnicodeCMap, byteLen: number): void {
  if (byteLen > 0 && byteLen <= 4 && !cmap.codeLengths.includes(byteLen)) {
    cmap.codeLengths.push(byteLen);
    cmap.codeLengths.sort((a, b) => b - a); // prefer longer code matches when ambiguous
  }
}

function addBfChar(cmap: PdfToUnicodeCMap, byteLen: number, code: number, unicode: string): void {
  if (!unicode) return;
  let byLen = cmap.bfChars.get(byteLen);
  if (!byLen) {
    byLen = new Map();
    cmap.bfChars.set(byteLen, byLen);
  }
  byLen.set(code, unicode);
  recordCMapCodeLength(cmap, byteLen);
  cmap.entryCount += 1;
}

function isWordCharCode(code: number): boolean {
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 95
  );
}

function findKeywordToken(haystack: string, keyword: string, fromIdx: number): number {
  let idx = haystack.indexOf(keyword, fromIdx);
  while (idx >= 0) {
    const beforeOk = idx === 0 || !isWordCharCode(haystack.charCodeAt(idx - 1));
    const end = idx + keyword.length;
    const afterOk = end >= haystack.length || !isWordCharCode(haystack.charCodeAt(end));
    if (beforeOk && afterOk) return idx;
    idx = haystack.indexOf(keyword, idx + keyword.length);
  }
  return -1;
}

function forEachCMapSection(
  text: string,
  beginKw: string,
  endKw: string,
  cb: (body: string) => void,
): void {
  let cursor = 0;
  const MAX_SECTIONS = 4096;
  let count = 0;
  while (cursor < text.length && count < MAX_SECTIONS) {
    const start = findKeywordToken(text, beginKw, cursor);
    if (start < 0) break;
    const bodyStart = start + beginKw.length;
    const end = findKeywordToken(text, endKw, bodyStart);
    if (end < 0) break;
    cb(text.slice(bodyStart, end));
    cursor = end + endKw.length;
    count++;
  }
}

/** Parses PDF `/ToUnicode` CMap `begincodespacerange`, `beginbfchar`, and `beginbfrange` sections (linear-time indexOf scan). */
export function parseToUnicodeCMap(text: string): PdfToUnicodeCMap {
  const cmap = createEmptyCMap();
  // Strip PostScript/PDF comments so % inside CMap doesn't confuse scanners.
  const stripped = text.replace(/%[^\r\n]*/g, ' ');

  forEachCMapSection(stripped, 'begincodespacerange', 'endcodespacerange', (body) => {
    const pairRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let p: RegExpExecArray | null;
    while ((p = pairRe.exec(body))) {
      const lo = hexToUint(p[1]);
      const hi = hexToUint(p[2]);
      if (lo && hi && lo.byteLen === hi.byteLen && lo.value <= hi.value) {
        cmap.codespaces.push({ lo: lo.value, hi: hi.value, byteLen: lo.byteLen });
        recordCMapCodeLength(cmap, lo.byteLen);
      }
    }
  });

  forEachCMapSection(stripped, 'beginbfchar', 'endbfchar', (body) => {
    const pairRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let p: RegExpExecArray | null;
    while ((p = pairRe.exec(body))) {
      const src = hexToUint(p[1]);
      if (!src) continue;
      const dst = decodeUtf16BeHex(p[2]);
      addBfChar(cmap, src.byteLen, src.value, dst);
    }
  });

  forEachCMapSection(stripped, 'beginbfrange', 'endbfrange', (body) => {
    // Linear scanner for `<lo> <hi> <dstStart>` and `<lo> <hi> [<d1> <d2> ...]` (avoids [\s\S]*? backtracking)
    const entryRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>\s*(?:\[([^\]]*)\]|<([0-9A-Fa-f\s]+)>)/g;
    let e: RegExpExecArray | null;
    while ((e = entryRe.exec(body))) {
      const lo = hexToUint(e[1]);
      const hi = hexToUint(e[2]);
      if (!lo || !hi || lo.byteLen !== hi.byteLen || lo.value > hi.value) continue;
      const span = hi.value - lo.value + 1;
      if (span > MAX_BFRANGE_SPAN) continue;

      if (e[3] != null) {
        const arrRe = /<([0-9A-Fa-f\s]+)>/g;
        let idx = 0;
        let item: RegExpExecArray | null;
        while ((item = arrRe.exec(e[3])) && idx < span) {
          const dst = decodeUtf16BeHex(item[1]);
          addBfChar(cmap, lo.byteLen, lo.value + idx, dst);
          idx += 1;
        }
      } else if (e[4] != null) {
        const baseUnits = hexToUtf16Units(e[4]);
        if (baseUnits.length > 0) {
          cmap.bfRanges.push({
            lo: lo.value,
            hi: hi.value,
            byteLen: lo.byteLen,
            baseUnits,
          });
          recordCMapCodeLength(cmap, lo.byteLen);
          cmap.entryCount += span;
        }
      }
    }
  });

  return cmap;
}

function mergeCMapInto(target: PdfToUnicodeCMap, source: PdfToUnicodeCMap): void {
  if (source.entryCount === 0) return;
  for (const cs of source.codespaces) {
    target.codespaces.push(cs);
    recordCMapCodeLength(target, cs.byteLen);
  }
  for (const [byteLen, map] of source.bfChars.entries()) {
    let dst = target.bfChars.get(byteLen);
    if (!dst) {
      dst = new Map();
      target.bfChars.set(byteLen, dst);
    }
    for (const [k, v] of map.entries()) {
      if (!dst.has(k)) dst.set(k, v);
    }
    recordCMapCodeLength(target, byteLen);
  }
  for (const r of source.bfRanges) {
    target.bfRanges.push(r);
    recordCMapCodeLength(target, r.byteLen);
  }
  target.entryCount += source.entryCount;
}

function lookupCMap(cmap: PdfToUnicodeCMap, byteLen: number, code: number): string | null {
  const direct = cmap.bfChars.get(byteLen)?.get(code);
  if (direct !== undefined) return direct;
  const ranges = cmap.bfRanges;
  for (let i = 0; i < ranges.length; i++) {
    const r = ranges[i];
    if (r.byteLen === byteLen && code >= r.lo && code <= r.hi) {
      const delta = code - r.lo;
      if (r.baseUnits.length === 1) {
        return String.fromCharCode((r.baseUnits[0] + delta) & 0xffff);
      }
      const units = r.baseUnits.slice();
      units[units.length - 1] = (units[units.length - 1] + delta) & 0xffff;
      return utf16UnitsToString(units);
    }
  }
  return null;
}

const cmapCodespaceLensCache = new WeakMap<PdfToUnicodeCMap, { count: number; lens: number[] }>();
function getSortedCodespaceLengths(cmap: PdfToUnicodeCMap): number[] {
  const count = cmap.codespaces.length;
  const cached = cmapCodespaceLensCache.get(cmap);
  if (cached && cached.count === count) return cached.lens;
  const set = new Set<number>();
  for (let i = 0; i < count; i++) set.add(cmap.codespaces[i].byteLen);
  const lens = Array.from(set).sort((a, b) => a - b);
  cmapCodespaceLensCache.set(cmap, { count, lens });
  return lens;
}

function readBigEndianUint(bytes: Uint8Array, pos: number, byteLen: number): number {
  let v = 0;
  for (let i = 0; i < byteLen; i++) {
    v = (v << 8) | bytes[pos + i];
  }
  return v >>> 0;
}

function decodeBytesWithCMap(bytes: Uint8Array, cmap: PdfToUnicodeCMap): { text: string; mapped: number; total: number } {
  let out = '';
  let mapped = 0;
  let total = 0;
  const hasCodespaces = cmap.codespaces.length > 0;
  const lengths = cmap.codeLengths.length > 0 ? cmap.codeLengths : [2, 1];
  // When codespaces exist, check shortest-to-longest byte lengths per Adobe CMap spec.
  const csLengths = hasCodespaces ? getSortedCodespaceLengths(cmap) : [];

  let pos = 0;
  while (pos < bytes.length) {
    let matchedLen = 0;
    let matchedCode = 0;

    if (hasCodespaces) {
      for (const len of csLengths) {
        if (pos + len > bytes.length) continue;
        const val = readBigEndianUint(bytes, pos, len);
        for (let i = 0; i < cmap.codespaces.length; i++) {
          const cs = cmap.codespaces[i];
          if (cs.byteLen === len && val >= cs.lo && val <= cs.hi) {
            matchedLen = len;
            matchedCode = val;
            break;
          }
        }
        if (matchedLen > 0) break;
      }
    }

    if (matchedLen > 0) {
      total += 1;
      const hit = lookupCMap(cmap, matchedLen, matchedCode);
      if (hit !== null) {
        out += hit;
        mapped += 1;
      } else if (matchedLen === 1 && (matchedCode === 9 || matchedCode === 10 || matchedCode === 13 || (matchedCode >= 32 && matchedCode < 127))) {
        out += String.fromCharCode(matchedCode);
      }
      pos += matchedLen;
      continue;
    }

    let found = false;
    for (const len of lengths) {
      if (pos + len > bytes.length) continue;
      const val = readBigEndianUint(bytes, pos, len);
      const hit = lookupCMap(cmap, len, val);
      if (hit !== null) {
        out += hit;
        mapped += 1;
        total += 1;
        pos += len;
        found = true;
        break;
      }
    }
    if (!found) {
      const step = lengths[0] && pos + lengths[0] <= bytes.length ? lengths[0] : 1;
      if (step === 1) {
        const b = bytes[pos];
        if (b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127)) {
          out += String.fromCharCode(b);
        }
      }
      total += 1;
      pos += step;
    }
  }
  return { text: out, mapped, total };
}

function decodePdfBytesFallback(bytes: Uint8Array): string {
  if (bytes.length === 0) return '';
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return UTF16BE_DECODER.decode(bytes.subarray(2));
  }
  let printable = 0;
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i];
    if (b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127) || b >= 0xa0) {
      printable += 1;
    }
  }
  if (printable < bytes.length * 0.6) return '';
  return LATIN1_DECODER.decode(bytes);
}

function decodePdfHex(
  hex: string,
  activeFontCMap: PdfToUnicodeCMap | null | undefined,
  mergedCMap: PdfToUnicodeCMap,
): string {
  const bytes = hexToBytes(hex);
  if (bytes.length === 0) return '';
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return UTF16BE_DECODER.decode(bytes.subarray(2));
  }
  // If active font explicitly resolved to a font with a ToUnicode CMap, use it.
  if (activeFontCMap && activeFontCMap.entryCount > 0) {
    const res = decodeBytesWithCMap(bytes, activeFontCMap);
    if (res.mapped > 0) return res.text;
  }
  // If active font was explicitly known to have NO ToUnicode CMap (`null`), don't guess from another font.
  if (activeFontCMap === undefined && mergedCMap.entryCount > 0) {
    const res = decodeBytesWithCMap(bytes, mergedCMap);
    if (res.mapped > 0) return res.text;
  }
  return decodePdfBytesFallback(bytes);
}

function decodePdfLiteralBytes(
  bytes: Uint8Array,
  activeFontCMap: PdfToUnicodeCMap | null | undefined,
): string {
  if (bytes.length === 0) return '';
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return UTF16BE_DECODER.decode(bytes.subarray(2));
  }
  if (activeFontCMap && activeFontCMap.entryCount > 0) {
    const res = decodeBytesWithCMap(bytes, activeFontCMap);
    if (res.mapped > 0) return res.text;
  }
  return LATIN1_DECODER.decode(bytes);
}

interface PdfStreamBlock {
  objId: number | null;
  dictText: string;
  text: string;
  isCMap: boolean;
  skipContent: boolean;
}

function isPdfDelimiterOrSpace(code: number): boolean {
  return (
    code <= 32 ||
    code === 0x28 || // (
    code === 0x29 || // )
    code === 0x3c || // <
    code === 0x3e || // >
    code === 0x5b || // [
    code === 0x5d || // ]
    code === 0x7b || // {
    code === 0x7d || // }
    code === 0x2f || // /
    code === 0x25 // %
  );
}

function isCjkChar(ch: string): boolean {
  if (!ch) return false;
  const code = ch.charCodeAt(0);
  return (
    (code >= 0x4e00 && code <= 0x9fff) ||
    (code >= 0x3400 && code <= 0x4dbf) ||
    (code >= 0x3000 && code <= 0x303f) ||
    (code >= 0xff00 && code <= 0xffef)
  );
}

type PdfOperand =
  | { kind: 'literal'; bytes: Uint8Array }
  | { kind: 'hex'; hex: string }
  | { kind: 'number'; value: number }
  | { kind: 'name'; value: string }
  | { kind: 'array'; items: PdfOperand[] };

function readPdfLiteralToken(src: string, start: number): { bytes: Uint8Array; next: number } {
  const bytes: number[] = [];
  let depth = 1;
  let i = start + 1;
  while (i < src.length && depth > 0) {
    const ch = src.charCodeAt(i);
    if (ch === 0x5c) {
      // Backslash escape
      i += 1;
      if (i >= src.length) break;
      const esc = src.charCodeAt(i);
      if (esc === 0x6e) { bytes.push(0x0a); i += 1; } // \n
      else if (esc === 0x72) { bytes.push(0x0d); i += 1; } // \r
      else if (esc === 0x74) { bytes.push(0x09); i += 1; } // \t
      else if (esc === 0x62) { bytes.push(0x08); i += 1; } // \b
      else if (esc === 0x66) { bytes.push(0x0c); i += 1; } // \f
      else if (esc === 0x28 || esc === 0x29 || esc === 0x5c) { bytes.push(esc); i += 1; }
      else if (esc === 0x0d) {
        // Line continuation \\\r or \\\r\n
        i += src.charCodeAt(i + 1) === 0x0a ? 2 : 1;
      } else if (esc === 0x0a) {
        i += 1;
      } else if (esc >= 0x30 && esc <= 0x37) {
        // Octal escape \ddd (1 to 3 octal digits)
        let oct = esc - 0x30;
        i += 1;
        for (let k = 0; k < 2 && i < src.length; k++) {
          const d = src.charCodeAt(i);
          if (d >= 0x30 && d <= 0x37) {
            oct = (oct << 3) | (d - 0x30);
            i += 1;
          } else {
            break;
          }
        }
        bytes.push(oct & 0xff);
      } else {
        bytes.push(esc & 0xff);
        i += 1;
      }
      continue;
    }
    if (ch === 0x28) {
      depth += 1;
      bytes.push(ch);
      i += 1;
      continue;
    }
    if (ch === 0x29) {
      depth -= 1;
      if (depth > 0) bytes.push(ch);
      i += 1;
      continue;
    }
    bytes.push(ch & 0xff);
    i += 1;
  }
  return { bytes: new Uint8Array(bytes), next: i };
}

function readPdfHexToken(src: string, start: number): { hex: string; next: number } {
  const close = src.indexOf('>', start + 1);
  if (close < 0) return { hex: src.slice(start + 1), next: src.length };
  return { hex: src.slice(start + 1, close), next: close + 1 };
}

function readPdfArrayToken(src: string, start: number): { items: PdfOperand[]; next: number } {
  const items: PdfOperand[] = [];
  let i = start + 1;
  while (i < src.length) {
    const ch = src.charCodeAt(i);
    if (ch <= 32) { i += 1; continue; }
    if (ch === 0x25) {
      // Comment inside array
      while (i < src.length && src.charCodeAt(i) !== 0x0a && src.charCodeAt(i) !== 0x0d) i += 1;
      continue;
    }
    if (ch === 0x5d) {
      return { items, next: i + 1 };
    }
    if (ch === 0x28) {
      const lit = readPdfLiteralToken(src, i);
      items.push({ kind: 'literal', bytes: lit.bytes });
      i = lit.next;
      continue;
    }
    if (ch === 0x3c) {
      if (src.charCodeAt(i + 1) === 0x3c) {
        // Skip nested dictionary inside array
        i += 2;
        let dictDepth = 1;
        while (i + 1 < src.length && dictDepth > 0) {
          if (src.charCodeAt(i) === 0x3c && src.charCodeAt(i + 1) === 0x3c) { dictDepth++; i += 2; }
          else if (src.charCodeAt(i) === 0x3e && src.charCodeAt(i + 1) === 0x3e) { dictDepth--; i += 2; }
          else i += 1;
        }
        continue;
      }
      const hex = readPdfHexToken(src, i);
      items.push({ kind: 'hex', hex: hex.hex });
      i = hex.next;
      continue;
    }
    if (ch === 0x5b) {
      const nested = readPdfArrayToken(src, i);
      items.push({ kind: 'array', items: nested.items });
      i = nested.next;
      continue;
    }
    if (ch === 0x2f) {
      let j = i + 1;
      while (j < src.length && !isPdfDelimiterOrSpace(src.charCodeAt(j))) j += 1;
      items.push({ kind: 'name', value: src.slice(i + 1, j) });
      i = j;
      continue;
    }
    let j = i;
    while (j < src.length && !isPdfDelimiterOrSpace(src.charCodeAt(j))) j += 1;
    const tok = src.slice(i, j);
    if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(tok)) {
      items.push({ kind: 'number', value: Number(tok) });
    }
    i = j > i ? j : i + 1;
  }
  return { items, next: i };
}

/**
 * Balanced PDF content-stream scanner supporting `(literal)`, `<hex>`, `[...] TJ`,
 * `Tj`, `'`, `"`, `Tf`, `Td`/`TD`/`Tm`/`T*`, and ToUnicode CMaps.
 */
function scanPdfContentStream(
  src: string,
  streamFontMap: Map<string, PdfToUnicodeCMap | null> | null,
  globalFontMap: Map<string, PdfToUnicodeCMap | null>,
  mergedCMap: PdfToUnicodeCMap,
  requireTextObject: boolean,
): string {
  const lines: string[] = [];
  let curLine = '';
  let totalLen = 0;
  let inTextObj = !requireTextObject;
  let activeFontName: string | null = null;
  let lastTmY: number | null = null;
  const operands: PdfOperand[] = [];

  const flushLine = () => {
    if (curLine) {
      lines.push(curLine);
      totalLen += curLine.length + 1;
      curLine = '';
    }
  };

  const resolveActiveCMap = (): PdfToUnicodeCMap | null | undefined => {
    if (!activeFontName) return undefined;
    if (streamFontMap && streamFontMap.has(activeFontName)) {
      return streamFontMap.get(activeFontName);
    }
    if (globalFontMap.has(activeFontName)) {
      return globalFontMap.get(activeFontName);
    }
    return undefined;
  };

  const decodeOperandString = (op: PdfOperand | undefined): string => {
    if (!op) return '';
    const cmap = resolveActiveCMap();
    if (op.kind === 'hex') return decodePdfHex(op.hex, cmap, mergedCMap);
    if (op.kind === 'literal') return decodePdfLiteralBytes(op.bytes, cmap);
    return '';
  };

  const pushOperand = (op: PdfOperand) => {
    if (operands.length >= 16) operands.shift();
    operands.push(op);
  };

  let i = 0;
  while (i < src.length && totalLen <= MAX_EXTRACTED_CHARS) {
    const ch = src.charCodeAt(i);
    if (ch <= 32) { i += 1; continue; }
    if (ch === 0x25) {
      while (i < src.length && src.charCodeAt(i) !== 0x0a && src.charCodeAt(i) !== 0x0d) i += 1;
      continue;
    }
    if (ch === 0x28) {
      const lit = readPdfLiteralToken(src, i);
      pushOperand({ kind: 'literal', bytes: lit.bytes });
      i = lit.next;
      continue;
    }
    if (ch === 0x3c) {
      if (src.charCodeAt(i + 1) === 0x3c) {
        // Skip inline dictionary `<< ... >>`
        i += 2;
        let dictDepth = 1;
        while (i + 1 < src.length && dictDepth > 0) {
          if (src.charCodeAt(i) === 0x3c && src.charCodeAt(i + 1) === 0x3c) { dictDepth++; i += 2; }
          else if (src.charCodeAt(i) === 0x3e && src.charCodeAt(i + 1) === 0x3e) { dictDepth--; i += 2; }
          else i += 1;
        }
        continue;
      }
      const hex = readPdfHexToken(src, i);
      pushOperand({ kind: 'hex', hex: hex.hex });
      i = hex.next;
      continue;
    }
    if (ch === 0x5b) {
      const arr = readPdfArrayToken(src, i);
      pushOperand({ kind: 'array', items: arr.items });
      i = arr.next;
      continue;
    }
    if (ch === 0x2f) {
      let j = i + 1;
      while (j < src.length && !isPdfDelimiterOrSpace(src.charCodeAt(j))) j += 1;
      pushOperand({ kind: 'name', value: src.slice(i + 1, j) });
      i = j;
      continue;
    }
    if (ch === 0x27 || ch === 0x22) {
      // PDF text operators `'` (next line + show) and `"` (word/char spacing + next line + show)
      if (inTextObj) {
        flushLine();
        const piece = decodeOperandString(operands[operands.length - 1]);
        if (piece) curLine += piece;
      }
      operands.length = 0;
      i += 1;
      continue;
    }
    if (isPdfDelimiterOrSpace(ch)) {
      i += 1;
      continue;
    }

    let j = i;
    while (j < src.length && !isPdfDelimiterOrSpace(src.charCodeAt(j))) j += 1;
    const token = src.slice(i, j);
    i = j;

    if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(token)) {
      pushOperand({ kind: 'number', value: Number(token) });
      continue;
    }

    // PDF Operator
    if (token === 'BT') {
      inTextObj = true;
      lastTmY = null;
    } else if (token === 'ET') {
      flushLine();
      if (requireTextObject) inTextObj = false;
      lastTmY = null;
    } else if (token === 'Tf') {
      const fontOp = operands.length >= 2 ? operands[operands.length - 2] : undefined;
      if (fontOp && fontOp.kind === 'name') {
        activeFontName = fontOp.value;
      }
    } else if (inTextObj && token === 'Tj') {
      const piece = decodeOperandString(operands[operands.length - 1]);
      if (piece) curLine += piece;
    } else if (inTextObj && token === 'TJ') {
      const arrOp = operands[operands.length - 1];
      if (arrOp && arrOp.kind === 'array') {
        let pendingSpace = false;
        for (const item of arrOp.items) {
          if (item.kind === 'number') {
            if (item.value <= -200) pendingSpace = true;
          } else if (item.kind === 'hex' || item.kind === 'literal') {
            const piece = decodeOperandString(item);
            if (!piece) continue;
            if (
              pendingSpace &&
              curLine.length > 0 &&
              !/\s$/.test(curLine) &&
              !/^\s/.test(piece) &&
              !isCjkChar(curLine[curLine.length - 1]) &&
              !isCjkChar(piece[0])
            ) {
              curLine += ' ';
            }
            pendingSpace = false;
            curLine += piece;
          }
        }
      }
    } else if (inTextObj && token === 'T*') {
      flushLine();
    } else if (inTextObj && (token === 'Td' || token === 'TD')) {
      const ty = operands[operands.length - 1];
      if (ty && ty.kind === 'number' && Math.abs(ty.value) > 0.5) {
        flushLine();
      }
    } else if (inTextObj && token === 'Tm') {
      const ty = operands[operands.length - 1];
      if (ty && ty.kind === 'number') {
        if (lastTmY !== null && Math.abs(ty.value - lastTmY) > 1) {
          flushLine();
        }
        lastTmY = ty.value;
      }
    }
    operands.length = 0;
  }

  flushLine();
  return lines.join('\n');
}

function parseFontRefMap(dictFragment: string): Map<string, number> {
  const map = new Map<string, number>();
  const re = /\/([A-Za-z0-9_.-]+)\s+(\d+)\s+\d+\s+R\b/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(dictFragment))) {
    map.set(m[1], Number(m[2]));
  }
  return map;
}

function extractBalancedDict(src: string, openPos: number): string {
  if (src[openPos] !== '<' || src[openPos + 1] !== '<') return '';
  let depth = 1;
  let i = openPos + 2;
  while (i + 1 < src.length && depth > 0) {
    if (src[i] === '<' && src[i + 1] === '<') { depth++; i += 2; }
    else if (src[i] === '>' && src[i + 1] === '>') { depth--; i += 2; }
    else i += 1;
  }
  return src.slice(openPos + 2, Math.max(openPos + 2, i - 2));
}

function resolvePdfFontMappings(
  nonStreamPdf: string,
  cmapByObjId: Map<number, PdfToUnicodeCMap>,
): {
  contentObjToFontMap: Map<number, Map<string, PdfToUnicodeCMap | null>>;
  globalFontMap: Map<string, PdfToUnicodeCMap | null>;
} {
  const objBodies = new Map<number, string>();
  const objRe = /(?:^|[\r\n\s])(\d+)\s+\d+\s+obj\b/g;
  let m: RegExpExecArray | null;
  while ((m = objRe.exec(nonStreamPdf))) {
    const id = Number(m[1]);
    const bodyStart = m.index + m[0].length;
    const endIdx = nonStreamPdf.indexOf('endobj', bodyStart);
    if (endIdx < 0) continue;
    objBodies.set(id, nonStreamPdf.slice(bodyStart, endIdx));
  }

  // 1. Font object ID -> ToUnicode CMap (or null if font has no ToUnicode)
  const fontObjToCMap = new Map<number, PdfToUnicodeCMap | null>();
  for (const [id, body] of objBodies.entries()) {
    const tu = /\/ToUnicode\s+(\d+)\s+\d+\s+R\b/.exec(body);
    if (tu) {
      const cmapObj = Number(tu[1]);
      fontObjToCMap.set(id, cmapByObjId.get(cmapObj) ?? null);
    } else if (/\/Type\s*\/Font\b/.test(body)) {
      fontObjToCMap.set(id, null);
    }
  }

  const resolveFontsFromResources = (resBody: string): Map<string, PdfToUnicodeCMap | null> => {
    const out = new Map<string, PdfToUnicodeCMap | null>();
    const fontInline = /\/Font\s*<</.exec(resBody);
    let fontDictText = '';
    if (fontInline) {
      fontDictText = extractBalancedDict(resBody, fontInline.index + fontInline[0].length - 2);
    } else {
      const fontIndirect = /\/Font\s+(\d+)\s+\d+\s+R\b/.exec(resBody);
      if (fontIndirect) {
        fontDictText = objBodies.get(Number(fontIndirect[1])) ?? '';
      }
    }
    if (!fontDictText) return out;
    for (const [name, fontId] of parseFontRefMap(fontDictText).entries()) {
      if (fontObjToCMap.has(fontId)) {
        out.set(name, fontObjToCMap.get(fontId) ?? null);
      }
    }
    return out;
  };

  // 2. Map each Page's /Contents stream object IDs to that Page's /Resources /Font map
  const contentObjToFontMap = new Map<number, Map<string, PdfToUnicodeCMap | null>>();
  const globalFontMap = new Map<string, PdfToUnicodeCMap | null>();

  for (const body of objBodies.values()) {
    let resText = '';
    const resInline = /\/Resources\s*<</.exec(body);
    if (resInline) {
      resText = extractBalancedDict(body, resInline.index + resInline[0].length - 2);
    } else {
      const resRef = /\/Resources\s+(\d+)\s+\d+\s+R\b/.exec(body);
      if (resRef) resText = objBodies.get(Number(resRef[1])) ?? '';
    }
    if (!resText) continue;

    const pageFonts = resolveFontsFromResources(resText);
    if (pageFonts.size === 0) continue;

    for (const [name, cmap] of pageFonts.entries()) {
      if (!globalFontMap.has(name) || (globalFontMap.get(name) === null && cmap !== null)) {
        globalFontMap.set(name, cmap);
      }
    }

    const contentIds: number[] = [];
    const singleContent = /\/Contents\s+(\d+)\s+\d+\s+R\b/.exec(body);
    if (singleContent) {
      contentIds.push(Number(singleContent[1]));
    } else {
      const arrContent = /\/Contents\s*\[([\s\S]*?)\]/.exec(body);
      if (arrContent) {
        const refRe = /(\d+)\s+\d+\s+R\b/g;
        let r: RegExpExecArray | null;
        while ((r = refRe.exec(arrContent[1]))) {
          contentIds.push(Number(r[1]));
        }
      }
    }
    for (const cid of contentIds) {
      contentObjToFontMap.set(cid, pageFonts);
    }
  }

  return { contentObjToFontMap, globalFontMap };
}

/**
 * Extracts text from uncompressed and FlateDecode PDF streams, including Chinese/CJK
 * Type0 CID fonts via `/ToUnicode` CMaps, with hard decompression bomb limits.
 */
export async function extractPdfText(bytes: Uint8Array): Promise<string> {
  const latin = new TextDecoder('latin1').decode(bytes);
  const streams: PdfStreamBlock[] = [];
  const streamRanges: Array<[number, number]> = [];
  let totalInflatedBytes = 0;

  // Locate every `stream\r?\n ... endstream` block in the PDF.
  const streamMarkerRe = /stream(?:\r\n|\n)/g;
  let match: RegExpExecArray | null;
  while ((match = streamMarkerRe.exec(latin))) {
    // Reject words ending with `stream` (such as `endstream`).
    if (match.index > 0) {
      const prev = latin.charCodeAt(match.index - 1);
      if (
        (prev >= 65 && prev <= 90) ||
        (prev >= 97 && prev <= 122) ||
        (prev >= 48 && prev <= 57) ||
        prev === 95
      ) {
        continue;
      }
    }

    const dataStart = match.index + match[0].length;
    // Widen lookback up to 1024 chars (bounded by previous endobj/endstream) for long dicts.
    const lookbackStart = Math.max(0, match.index - 1024);
    let dictText = latin.slice(lookbackStart, match.index);
    const lastEndObj = dictText.lastIndexOf('endobj');
    const lastEndStream = dictText.lastIndexOf('endstream');
    const cut = Math.max(lastEndObj, lastEndStream);
    if (cut >= 0) {
      dictText = dictText.slice(cut);
    }

    // Prefer explicit direct `/Length N` if `endstream` immediately follows it.
    let endStreamPos = -1;
    const lenMatch = /\/Length\s+(\d+)\b(?!\s+\d+\s+R\b)/.exec(dictText);
    if (lenMatch) {
      const declared = Number(lenMatch[1]);
      if (Number.isFinite(declared) && declared >= 0 && dataStart + declared <= bytes.length) {
        const probe = latin.slice(dataStart + declared, Math.min(latin.length, dataStart + declared + 24));
        const relEnd = probe.indexOf('endstream');
        if (relEnd >= 0) {
          endStreamPos = dataStart + declared + relEnd;
        }
      }
    }
    if (endStreamPos < 0) {
      endStreamPos = latin.indexOf('endstream', dataStart);
    }
    if (endStreamPos < 0) continue;

    // Trim the single PDF EOL right before `endstream`.
    let dataEnd = endStreamPos;
    if (dataEnd > dataStart && bytes[dataEnd - 1] === 0x0a) dataEnd -= 1;
    if (dataEnd > dataStart && bytes[dataEnd - 1] === 0x0d) dataEnd -= 1;

    const rangeEnd = endStreamPos + 'endstream'.length;
    streamRanges.push([match.index, rangeEnd]);
    // Advance regex past `endstream` so stream contents aren't re-matched.
    streamMarkerRe.lastIndex = rangeEnd;

    // Extract enclosing indirect object ID if present.
    let objId: number | null = null;
    const objMatches = Array.from(dictText.matchAll(/(?:^|[\r\n\s])(\d+)\s+\d+\s+obj\b/g));
    if (objMatches.length > 0) {
      objId = Number(objMatches[objMatches.length - 1][1]);
    }

    const hasAnyFilter = /\/Filter\b/.test(dictText);
    const isFlate = /\/Filter\s*(?:\/FlateDecode\b|\[\s*\/FlateDecode\s*\])/.test(dictText);
    const skipContent =
      /\/Subtype\s*\/Image\b/.test(dictText) ||
      /\/Type\s*\/(?:XRef|Metadata|ObjStm)\b/.test(dictText) ||
      /\/Length1\b/.test(dictText);

    if (skipContent && !dictText.includes('CMap')) {
      continue;
    }

    const slice = bytes.subarray(dataStart, dataEnd);
    let decodedBytes: Uint8Array | null = null;

    if (isFlate) {
      if (typeof DecompressionStream === 'undefined') continue;
      const remaining = MAX_DOC_DECOMPRESSED_BYTES - totalInflatedBytes;
      if (remaining <= 0) {
        throw new PdfDecompressionLimitError(
          'PDF 解压总大小超出安全上限 (48 MB) / PDF total decompressed size exceeds safety limit (48 MB)',
        );
      }
      const cap = Math.min(MAX_PDF_STREAM_BYTES, remaining);
      try {
        decodedBytes = await inflateZlib(slice, cap);
      } catch (err) {
        if (err instanceof PdfDecompressionLimitError) throw err;
        // Retry once after stripping any trailing whitespace bytes before endstream.
        let trimEnd = slice.length;
        while (trimEnd > 0 && (slice[trimEnd - 1] === 0x0a || slice[trimEnd - 1] === 0x0d || slice[trimEnd - 1] === 0x20)) {
          trimEnd -= 1;
        }
        if (trimEnd > 0 && trimEnd < slice.length) {
          try {
            decodedBytes = await inflateZlib(slice.subarray(0, trimEnd), cap);
          } catch (retryErr) {
            if (retryErr instanceof PdfDecompressionLimitError) throw retryErr;
          }
        }
      }
      if (decodedBytes) {
        totalInflatedBytes += decodedBytes.byteLength;
      }
    } else if (!hasAnyFilter) {
      if (totalInflatedBytes + slice.byteLength > MAX_DOC_DECOMPRESSED_BYTES) {
        throw new PdfDecompressionLimitError(
          'PDF 解压总大小超出安全上限 (48 MB) / PDF total decompressed size exceeds safety limit (48 MB)',
        );
      }
      decodedBytes = slice;
      totalInflatedBytes += slice.byteLength;
    }

    if (decodedBytes && decodedBytes.byteLength > 0) {
      const text = new TextDecoder('latin1').decode(decodedBytes);
      const isCMap =
        text.includes('beginbfchar') || text.includes('beginbfrange') || text.includes('begincmap');
      streams.push({ objId, dictText, text, isCMap, skipContent });
    }
  }

  // Reconstruct non-stream portion of PDF (object dictionaries + any top-level uncompressed BT...ET).
  let nonStreamPdf = '';
  let cursor = 0;
  for (const [s, e] of streamRanges) {
    if (s > cursor) nonStreamPdf += latin.slice(cursor, s);
    nonStreamPdf += '\n';
    cursor = Math.max(cursor, e);
  }
  if (cursor < latin.length) nonStreamPdf += latin.slice(cursor);

  // Pass 2: Parse all `/ToUnicode` CMaps across decoded streams (and any uncompressed CMap outside streams).
  const cmapByObjId = new Map<number, PdfToUnicodeCMap>();
  const mergedCMap = createEmptyCMap();
  for (const st of streams) {
    if (!st.isCMap) continue;
    const cmap = parseToUnicodeCMap(st.text);
    if (cmap.entryCount > 0) {
      if (st.objId != null) cmapByObjId.set(st.objId, cmap);
      mergeCMapInto(mergedCMap, cmap);
    }
  }
  if (nonStreamPdf.includes('beginbfchar') || nonStreamPdf.includes('beginbfrange')) {
    const inlineCMap = parseToUnicodeCMap(nonStreamPdf);
    mergeCMapInto(mergedCMap, inlineCMap);
  }

  // Pass 3: Resolve per-font & per-page CMap references.
  const { contentObjToFontMap, globalFontMap } = resolvePdfFontMappings(nonStreamPdf, cmapByObjId);

  // Pass 4: Collect text from BOTH uncompressed outside-stream content AND all decoded content streams.
  const parts: string[] = [];
  if (nonStreamPdf.includes('BT') && (nonStreamPdf.includes('Tj') || nonStreamPdf.includes('TJ'))) {
    const outside = scanPdfContentStream(nonStreamPdf, null, globalFontMap, mergedCMap, true);
    if (outside.trim()) parts.push(outside);
  }

  for (const st of streams) {
    if (st.isCMap || st.skipContent) continue;
    const hasTextOps =
      st.text.includes('Tj') || st.text.includes('TJ') || st.text.includes('BT');
    if (!hasTextOps) continue;
    const streamFontMap = st.objId != null ? (contentObjToFontMap.get(st.objId) ?? null) : null;
    const extracted = scanPdfContentStream(
      st.text,
      streamFontMap,
      globalFontMap,
      mergedCMap,
      st.text.includes('BT'),
    );
    if (extracted.trim()) parts.push(extracted);
  }

  return parts.join('\n');
}

async function inflateZlib(
  payload: Uint8Array,
  maxBytes = MAX_PDF_STREAM_BYTES,
): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('DecompressionStream unavailable');
  }
  const ds = new DecompressionStream('deflate');
  const writer = ds.writable.getWriter();
  const reader = ds.readable.getReader();

  // Copy into a fresh Uint8Array backed by a plain ArrayBuffer (required by strict DOM lib in vue-tsc).
  const copy = new Uint8Array(payload.byteLength);
  copy.set(payload);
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
          const limitMb = Math.max(1, Math.round(maxBytes / (1024 * 1024)));
          throw new PdfDecompressionLimitError(
            `PDF 流解压大小超出安全上限 (${limitMb} MB) / PDF stream decompressed size exceeds safety limit (${limitMb} MB)`,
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

// ---------- OLE2 / CFBF (Compound File Binary Format) + Legacy .doc / .ppt Extractors ----------

const CFBF_SIGNATURE = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] as const;
const CFBF_MAX_REG_SECT = 0xfffffffa;
const CFBF_END_OF_CHAIN = 0xfffffffe;
const CFBF_FREE_SECT = 0xffffffff;
const CFBF_NO_STREAM = 0xffffffff;

function readU16LE(buf: Uint8Array, off: number): number {
  return buf[off] | (buf[off + 1] << 8);
}

function readU32LE(buf: Uint8Array, off: number): number {
  return (
    (buf[off] |
      (buf[off + 1] << 8) |
      (buf[off + 2] << 16) |
      (buf[off + 3] << 24)) >>>
    0
  );
}

function isZipSignature(bytes: Uint8Array): boolean {
  return (
    bytes.length >= 4 &&
    bytes[0] === 0x50 &&
    bytes[1] === 0x4b &&
    bytes[2] === 0x03 &&
    bytes[3] === 0x04
  );
}

function isCfbfSignature(bytes: Uint8Array): boolean {
  if (bytes.length < 512) return false;
  for (let i = 0; i < CFBF_SIGNATURE.length; i++) {
    if (bytes[i] !== CFBF_SIGNATURE[i]) return false;
  }
  return true;
}

interface CfbfDirEntry {
  name: string;
  objectType: number;
  leftSibling: number;
  rightSibling: number;
  childId: number;
  startSector: number;
  size: number;
}

export interface CfbfReader {
  getStream(name: string): Uint8Array | null;
  hasStream(name: string): boolean;
}

export function parseCfbf(bytes: Uint8Array): CfbfReader {
  if (!isCfbfSignature(bytes)) {
    throw new Error('不是有效的 OLE2 / CFBF 复合文档 / Not a valid OLE2 / CFBF compound file');
  }
  const majorVersion = readU16LE(bytes, 0x1a);
  const byteOrder = readU16LE(bytes, 0x1c);
  if (byteOrder !== 0xfffe) {
    throw new Error('不支持的 OLE2 / CFBF 字节序 / Unsupported CFBF byte order');
  }
  const sectorShift = readU16LE(bytes, 0x1e);
  if (sectorShift !== 9 && sectorShift !== 12) {
    throw new Error(`无效的 CFBF 扇区大小移位 (${sectorShift}) / Invalid CFBF sector shift (${sectorShift})`);
  }
  const miniSectorShift = readU16LE(bytes, 0x20);
  if (miniSectorShift < 4 || miniSectorShift >= sectorShift) {
    throw new Error(
      `无效的 CFBF Mini 扇区移位 (${miniSectorShift}) / Invalid CFBF mini-sector shift (${miniSectorShift})`,
    );
  }
  const sectorSize = 1 << sectorShift;
  const miniSectorSize = 1 << miniSectorShift;
  const numFatSectors = readU32LE(bytes, 0x2c);
  const firstDirSector = readU32LE(bytes, 0x30);
  const miniStreamCutoff = readU32LE(bytes, 0x38);
  const firstMiniFatSector = readU32LE(bytes, 0x3c);
  const numMiniFatSectors = readU32LE(bytes, 0x40);
  const firstDifatSector = readU32LE(bytes, 0x44);
  const numDifatSectors = readU32LE(bytes, 0x48);

  const sectorSlice = (sid: number): Uint8Array | null => {
    if (sid > CFBF_MAX_REG_SECT) return null;
    const start = (sid + 1) * sectorSize;
    if (start < 0 || start >= bytes.length) return null;
    const end = Math.min(bytes.length, start + sectorSize);
    return bytes.subarray(start, end);
  };

  const totalFileSectors = Math.ceil(Math.max(0, bytes.length - sectorSize) / sectorSize) + 1;
  const maxFatSectors = Math.min(Math.max(109, totalFileSectors + 2), 131_072);
  const fatSectorLimit =
    numFatSectors > 0 ? Math.min(numFatSectors, maxFatSectors) : maxFatSectors;

  // 1. Collect FAT sector IDs from header DIFAT (109 slots) + chained DIFAT sectors.
  const fatSectorIds: number[] = [];
  for (let i = 0; i < 109 && fatSectorIds.length < fatSectorLimit; i++) {
    const sid = readU32LE(bytes, 0x4c + i * 4);
    if (sid <= CFBF_MAX_REG_SECT) {
      fatSectorIds.push(sid);
    }
  }
  if (
    firstDifatSector <= CFBF_MAX_REG_SECT &&
    numDifatSectors > 0 &&
    fatSectorIds.length < fatSectorLimit
  ) {
    const visitedDifat = new Set<number>();
    const entriesPerDifat = (sectorSize >>> 2) - 1;
    let difatSid = firstDifatSector;
    let difatSteps = 0;
    const maxDifatSteps = Math.min(numDifatSectors, totalFileSectors + 2, 65_536);
    while (
      difatSid <= CFBF_MAX_REG_SECT &&
      difatSteps < maxDifatSteps &&
      fatSectorIds.length < fatSectorLimit
    ) {
      if (visitedDifat.has(difatSid)) {
        throw new Error('OLE2/CFBF DIFAT 链表存在循环 / Cycle detected in CFBF DIFAT chain');
      }
      visitedDifat.add(difatSid);
      difatSteps += 1;
      const sec = sectorSlice(difatSid);
      if (!sec) break;
      for (let i = 0; i < entriesPerDifat && fatSectorIds.length < fatSectorLimit; i++) {
        const off = i * 4;
        if (off + 4 > sec.length) break;
        const sid = readU32LE(sec, off);
        if (sid <= CFBF_MAX_REG_SECT) {
          fatSectorIds.push(sid);
        }
      }
      const nextOff = entriesPerDifat * 4;
      if (nextOff + 4 > sec.length) break;
      difatSid = readU32LE(sec, nextOff);
    }
  }

  // 2. Build FAT table.
  const entriesPerSector = sectorSize >>> 2;
  const fat = new Uint32Array(fatSectorIds.length * entriesPerSector);
  fat.fill(CFBF_FREE_SECT);
  for (let f = 0; f < fatSectorIds.length; f++) {
    const sec = sectorSlice(fatSectorIds[f]);
    if (!sec) continue;
    const base = f * entriesPerSector;
    for (let j = 0; j < entriesPerSector; j++) {
      const off = j * 4;
      if (off + 4 > sec.length) break;
      fat[base + j] = readU32LE(sec, off);
    }
  }

  const readFatChain = (
    startSector: number,
    expectedSize: number | null,
    maxBytes = MAX_CFBF_STREAM_BYTES,
  ): Uint8Array => {
    if (expectedSize !== null && expectedSize > maxBytes) {
      throw new Error(
        'OLE2/CFBF 流体积超出安全上限 (32 MB) / CFBF stream size exceeds safety limit (32 MB)',
      );
    }
    if (
      expectedSize === 0 ||
      startSector === CFBF_END_OF_CHAIN ||
      startSector === CFBF_FREE_SECT ||
      startSector > CFBF_MAX_REG_SECT
    ) {
      return new Uint8Array(0);
    }
    const visited = new Set<number>();
    const chunks: Uint8Array[] = [];
    let totalRead = 0;
    let sid = startSector;
    while (sid !== CFBF_END_OF_CHAIN && sid !== CFBF_FREE_SECT) {
      if (sid > CFBF_MAX_REG_SECT) break;
      if (visited.has(sid)) {
        throw new Error('OLE2/CFBF FAT 链表存在循环 / Cycle detected in CFBF FAT chain');
      }
      visited.add(sid);
      const sec = sectorSlice(sid);
      if (!sec) break;
      if (expectedSize !== null) {
        const remaining = expectedSize - totalRead;
        if (remaining <= 0) break;
        const take = Math.min(sec.length, remaining);
        chunks.push(sec.subarray(0, take));
        totalRead += take;
        if (totalRead >= expectedSize) break;
      } else {
        if (totalRead + sec.length > maxBytes) {
          throw new Error(
            'OLE2/CFBF 流体积超出安全上限 (32 MB) / CFBF stream size exceeds safety limit (32 MB)',
          );
        }
        chunks.push(sec);
        totalRead += sec.length;
      }
      sid = sid < fat.length ? fat[sid] : CFBF_END_OF_CHAIN;
    }
    const out = new Uint8Array(totalRead);
    let pos = 0;
    for (const ch of chunks) {
      out.set(ch, pos);
      pos += ch.byteLength;
    }
    return out;
  };

  // 3. Parse Directory Entries.
  const dirBytes = readFatChain(firstDirSector, null, MAX_CFBF_STREAM_BYTES);
  const dirEntries: Array<CfbfDirEntry | null> = [];
  for (let off = 0; off + 128 <= dirBytes.length; off += 128) {
    const objectType = dirBytes[off + 0x42];
    if (objectType === 0) {
      dirEntries.push(null);
      continue;
    }
    const rawNameLen = Math.min(64, readU16LE(dirBytes, off + 0x40));
    let name = '';
    const charUnits = Math.floor(Math.max(0, rawNameLen) / 2);
    for (let c = 0; c < charUnits; c++) {
      const unit = readU16LE(dirBytes, off + c * 2);
      if (unit === 0) break;
      name += String.fromCharCode(unit);
    }
    const leftSibling = readU32LE(dirBytes, off + 0x44);
    const rightSibling = readU32LE(dirBytes, off + 0x48);
    const childId = readU32LE(dirBytes, off + 0x4c);
    const startSector = readU32LE(dirBytes, off + 0x74);
    const sizeLo = readU32LE(dirBytes, off + 0x78);
    const sizeHi = majorVersion >= 4 ? readU32LE(dirBytes, off + 0x7c) : 0;
    const size = sizeLo + sizeHi * 0x100000000;
    dirEntries.push({
      name,
      objectType,
      leftSibling,
      rightSibling,
      childId,
      startSector,
      size,
    });
  }

  const rootEntry = dirEntries.find((e) => e !== null && e.objectType === 5) ?? null;

  // 4. Lazily build MiniFAT and Root mini-stream.
  let miniFatCache: Uint32Array | null = null;
  let miniStreamCache: Uint8Array | null = null;

  const ensureMiniStream = (): { miniFat: Uint32Array; miniStream: Uint8Array } => {
    if (!miniFatCache) {
      if (firstMiniFatSector <= CFBF_MAX_REG_SECT && numMiniFatSectors > 0) {
        const mfBytes = readFatChain(firstMiniFatSector, null, MAX_CFBF_STREAM_BYTES);
        const count = mfBytes.length >>> 2;
        miniFatCache = new Uint32Array(count);
        for (let i = 0; i < count; i++) {
          miniFatCache[i] = readU32LE(mfBytes, i * 4);
        }
      } else {
        miniFatCache = new Uint32Array(0);
      }
    }
    if (!miniStreamCache) {
      if (rootEntry && rootEntry.size > 0 && rootEntry.startSector <= CFBF_MAX_REG_SECT) {
        miniStreamCache = readFatChain(rootEntry.startSector, rootEntry.size, MAX_CFBF_STREAM_BYTES);
      } else {
        miniStreamCache = new Uint8Array(0);
      }
    }
    return { miniFat: miniFatCache, miniStream: miniStreamCache };
  };

  const readMiniChain = (startMiniSector: number, expectedSize: number): Uint8Array => {
    if (expectedSize > MAX_CFBF_STREAM_BYTES) {
      throw new Error(
        'OLE2/CFBF 流体积超出安全上限 (32 MB) / CFBF stream size exceeds safety limit (32 MB)',
      );
    }
    if (
      expectedSize === 0 ||
      startMiniSector === CFBF_END_OF_CHAIN ||
      startMiniSector === CFBF_FREE_SECT ||
      startMiniSector > CFBF_MAX_REG_SECT
    ) {
      return new Uint8Array(0);
    }
    const { miniFat, miniStream } = ensureMiniStream();
    const visited = new Set<number>();
    const chunks: Uint8Array[] = [];
    let totalRead = 0;
    let msid = startMiniSector;
    while (msid !== CFBF_END_OF_CHAIN && msid !== CFBF_FREE_SECT) {
      if (msid > CFBF_MAX_REG_SECT) break;
      if (visited.has(msid)) {
        throw new Error('OLE2/CFBF MiniFAT 链表存在循环 / Cycle detected in CFBF MiniFAT chain');
      }
      visited.add(msid);
      const start = msid * miniSectorSize;
      if (start >= miniStream.length) break;
      const take = Math.min(miniSectorSize, miniStream.length - start, expectedSize - totalRead);
      if (take <= 0) break;
      chunks.push(miniStream.subarray(start, start + take));
      totalRead += take;
      if (totalRead >= expectedSize) break;
      msid = msid < miniFat.length ? miniFat[msid] : CFBF_END_OF_CHAIN;
    }
    const out = new Uint8Array(totalRead);
    let pos = 0;
    for (const ch of chunks) {
      out.set(ch, pos);
      pos += ch.byteLength;
    }
    return out;
  };

  const findEntry = (name: string): CfbfDirEntry | null => {
    const target = name.toLowerCase();
    // Prefer direct children of Root Storage (avoids matching streams inside embedded sub-storages).
    if (rootEntry && rootEntry.childId !== CFBF_NO_STREAM && rootEntry.childId < dirEntries.length) {
      const stack: number[] = [rootEntry.childId];
      const visited = new Set<number>();
      while (stack.length > 0) {
        const id = stack.pop()!;
        if (id === CFBF_NO_STREAM || id >= dirEntries.length || visited.has(id)) continue;
        visited.add(id);
        const entry = dirEntries[id];
        if (!entry) continue;
        if (entry.objectType === 2 && entry.name.toLowerCase() === target) {
          return entry;
        }
        if (entry.leftSibling !== CFBF_NO_STREAM) stack.push(entry.leftSibling);
        if (entry.rightSibling !== CFBF_NO_STREAM) stack.push(entry.rightSibling);
      }
    }
    // Fallback linear scan for minimal CFBF files without sibling tree pointers.
    for (const entry of dirEntries) {
      if (entry && entry.objectType === 2 && entry.name.toLowerCase() === target) {
        return entry;
      }
    }
    return null;
  };

  return {
    hasStream(name: string): boolean {
      return findEntry(name) !== null;
    },
    getStream(name: string): Uint8Array | null {
      const entry = findEntry(name);
      if (!entry) return null;
      if (entry.size === 0) return new Uint8Array(0);
      if (entry.size > MAX_CFBF_STREAM_BYTES) {
        throw new Error(
          'OLE2/CFBF 流体积超出安全上限 (32 MB) / CFBF stream size exceeds safety limit (32 MB)',
        );
      }
      const useMini =
        entry.size < miniStreamCutoff &&
        rootEntry !== null &&
        rootEntry.size > 0 &&
        rootEntry.startSector <= CFBF_MAX_REG_SECT;
      return useMini
        ? readMiniChain(entry.startSector, entry.size)
        : readFatChain(entry.startSector, entry.size, MAX_CFBF_STREAM_BYTES);
    },
  };
}

const HTML_SKIP_TAGS = new Set([
  'script',
  'style',
  'head',
  'noscript',
  'template',
  'fonts',
  'styles',
  'bindata',
  'documentproperties',
  'del',
]);

const HTML_BLOCK_CLOSE_TAGS = new Set([
  'p',
  'div',
  'h1',
  'h2',
  'h3',
  'h4',
  'h5',
  'h6',
  'li',
  'tr',
  'blockquote',
  'pre',
  'section',
  'article',
  'header',
  'footer',
  'table',
  'dt',
  'dd',
  'h',
]);

const HTML_NAMED_ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
  ensp: ' ',
  emsp: ' ',
  mdash: '\u2014',
  ndash: '\u2013',
  hellip: '\u2026',
  copy: '\u00a9',
  reg: '\u00ae',
  trade: '\u2122',
  ldquo: '\u201c',
  rdquo: '\u201d',
  lsquo: '\u2018',
  rsquo: '\u2019',
  middot: '\u00b7',
};

function htmlUnescape(input: string): string {
  return input.replace(/&(#x[0-9a-fA-F]+|#\d+|[a-zA-Z]+);/g, (all, ent: string) => {
    if (ent.startsWith('#x') || ent.startsWith('#X')) {
      const code = Number.parseInt(ent.slice(2), 16);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff
        ? String.fromCodePoint(code)
        : all;
    }
    if (ent.startsWith('#')) {
      const code = Number.parseInt(ent.slice(1), 10);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff
        ? String.fromCodePoint(code)
        : all;
    }
    const mapped = HTML_NAMED_ENTITIES[ent.toLowerCase()];
    return mapped !== undefined ? mapped : all;
  });
}

function decodeHtmlXmlBytes(bytes: Uint8Array): string {
  if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    return new TextDecoder('utf-16le', { fatal: false }).decode(bytes.subarray(2));
  }
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return new TextDecoder('utf-16be', { fatal: false }).decode(bytes.subarray(2));
  }
  const slice =
    bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf
      ? bytes.subarray(3)
      : bytes;
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(slice);
  } catch {
    try {
      return new TextDecoder('gb18030', { fatal: false }).decode(slice);
    } catch {
      return new TextDecoder('windows-1252', { fatal: false }).decode(slice);
    }
  }
}

function findTagEnd(src: string, lt: number): number {
  let quote = '';
  for (let i = lt + 1; i < src.length; i++) {
    const ch = src[i];
    if (quote) {
      if (ch === quote) quote = '';
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '>') {
      return i;
    }
  }
  return -1;
}

function findRawCloseTag(src: string, from: number, tagName: string): number {
  const needleLen = tagName.length;
  let i = from;
  while (i < src.length) {
    const lt = src.indexOf('</', i);
    if (lt < 0) return -1;
    if (
      lt + 2 + needleLen <= src.length &&
      src.slice(lt + 2, lt + 2 + needleLen).toLowerCase() === tagName
    ) {
      const after = src[lt + 2 + needleLen] ?? '';
      if (after === '>' || after === ' ' || after === '\t' || after === '\r' || after === '\n') {
        const gt = src.indexOf('>', lt + 2 + needleLen);
        return gt >= 0 ? gt + 1 : src.length;
      }
    }
    i = lt + 2;
  }
  return -1;
}

function extractHtmlOrXmlText(bytes: Uint8Array): string {
  const src = decodeHtmlXmlBytes(bytes).replace(/^\uFEFF/, '');
  let pos = 0;
  const parts: string[] = [];
  let outLen = 0;
  const skipStack: string[] = [];
  let preDepth = 0;
  let cellDepth = 0;

  const push = (s: string) => {
    if (!s) return;
    parts.push(s);
    outLen += s.length;
  };
  const endsWithWsOrEmpty = (): boolean => {
    if (parts.length === 0) return true;
    const last = parts[parts.length - 1];
    const c = last.charCodeAt(last.length - 1);
    return c === 10 || c === 9 || c === 32;
  };

  const appendText = (rawText: string) => {
    if (!rawText || skipStack.length > 0 || outLen >= MAX_EXTRACTED_CHARS) return;
    const unescaped = htmlUnescape(rawText);
    if (preDepth > 0) {
      push(unescaped);
      return;
    }
    const collapsed = unescaped.replace(/[\t\r\n ]+/g, ' ');
    if (collapsed === ' ') {
      if (endsWithWsOrEmpty()) return;
      push(' ');
      return;
    }
    const cleaned = endsWithWsOrEmpty() ? collapsed.replace(/^ +/, '') : collapsed;
    push(cleaned);
  };

  while (pos < src.length && outLen < MAX_EXTRACTED_CHARS) {
    // When inside raw <script> or <style>, jump directly to its matching closing tag.
    if (skipStack.length > 0) {
      const top = skipStack[skipStack.length - 1];
      if (top === 'script' || top === 'style') {
        const nextPos = findRawCloseTag(src, pos, top);
        if (nextPos < 0) break;
        skipStack.pop();
        pos = nextPos;
        continue;
      }
    }

    const lt = src.indexOf('<', pos);
    if (lt < 0) {
      appendText(src.slice(pos));
      break;
    }
    if (lt > pos) {
      appendText(src.slice(pos, lt));
    }
    if (src.startsWith('<!--', lt)) {
      const end = src.indexOf('-->', lt + 4);
      if (end < 0) break;
      pos = end + 3;
      continue;
    }
    if (src.startsWith('<![CDATA[', lt)) {
      const end = src.indexOf(']]>', lt + 9);
      const body = end < 0 ? src.slice(lt + 9) : src.slice(lt + 9, end);
      if (skipStack.length === 0) push(body);
      pos = end < 0 ? src.length : end + 3;
      continue;
    }
    const gt = findTagEnd(src, lt);
    if (gt < 0) break;
    const rawTag = src.slice(lt + 1, gt);
    pos = gt + 1;
    if (rawTag.startsWith('?') || rawTag.startsWith('!')) continue;
    const tag = parseTag(rawTag);
    const name = tag.local.toLowerCase();
    if (!name) continue;

    if (HTML_SKIP_TAGS.has(name)) {
      if (tag.closing) {
        const idx = skipStack.lastIndexOf(name);
        if (idx >= 0) skipStack.splice(idx);
      } else if (!tag.selfClosing) {
        skipStack.push(name);
      }
      continue;
    }
    if (skipStack.length > 0) continue;

    if (name === 'pre') {
      if (tag.closing) preDepth = Math.max(0, preDepth - 1);
      else if (!tag.selfClosing) preDepth += 1;
    }

    if (name === 'td' || name === 'th' || name === 'tc') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        outLen -= trimTrailingSpacesParts(parts);
        push('\t');
      } else if (!tag.selfClosing) {
        cellDepth += 1;
      }
      continue;
    }

    if (!tag.closing && (name === 'br' || name === 'hr' || name === 'cr')) {
      outLen -= trimTrailingSpacesParts(parts);
      push('\n');
      continue;
    }
    if (!tag.closing && name === 'tab') {
      push('\t');
      continue;
    }
    if (tag.closing && HTML_BLOCK_CLOSE_TAGS.has(name)) {
      if (name === 'p' && cellDepth > 0) {
        outLen -= trimTrailingSpacesParts(parts);
        push(' ');
      } else {
        outLen -= trimTrailingSpacesParts(parts, true);
        push('\n');
      }
    }
  }
  return normalizeExtracted(parts.join(''));
}

function cleanWordDocText(raw: string): string {
  const out: string[] = [];
  const fieldStack: Array<'inst' | 'result'> = [];
  let i = 0;
  let emitted = 0;
  while (i < raw.length && emitted < MAX_EXTRACTED_CHARS) {
    const code = raw.charCodeAt(i);
    if (code === 0x13) {
      fieldStack.push('inst');
      i += 1;
      continue;
    }
    if (code === 0x14) {
      if (fieldStack.length > 0) {
        fieldStack[fieldStack.length - 1] = 'result';
      }
      i += 1;
      continue;
    }
    if (code === 0x15) {
      if (fieldStack.length > 0) {
        fieldStack.pop();
      }
      i += 1;
      continue;
    }
    // Skip any character while any enclosing field frame is still in instruction mode.
    if (fieldStack.includes('inst')) {
      i += 1;
      continue;
    }
    if (code === 0x07) {
      // Count consecutive table markers: trailing \x07\x07 ends a row (\n); single \x07 ends a cell (\t).
      let run = 1;
      while (i + run < raw.length && raw.charCodeAt(i + run) === 0x07) {
        run += 1;
      }
      if (run === 1) {
        out.push('\t');
        emitted += 1;
      } else {
        for (let t = 0; t < run - 2; t++) {
          out.push('\t');
          emitted += 1;
        }
        out.push('\n');
        emitted += 1;
      }
      i += run;
      continue;
    }
    if (code === 0x0d) {
      out.push('\n');
      emitted += 1;
      i += i + 1 < raw.length && raw.charCodeAt(i + 1) === 0x0a ? 2 : 1;
      continue;
    }
    if (code === 0x0b || code === 0x0c || code === 0x0a) {
      out.push('\n');
      emitted += 1;
      i += 1;
      continue;
    }
    if (code === 0x09) {
      out.push('\t');
      emitted += 1;
      i += 1;
      continue;
    }
    if (code === 0x1e) {
      out.push('-');
      emitted += 1;
      i += 1;
      continue;
    }
    if (code < 0x20 || code === 0xfffc) {
      i += 1;
      continue;
    }
    out.push(raw[i]);
    emitted += 1;
    i += 1;
  }
  return normalizeExtracted(out.join(''));
}

function sniffDisguisedTextOffset(bytes: Uint8Array): number {
  let pos = 0;
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    pos = 3;
  }
  while (
    pos < bytes.length &&
    (bytes[pos] === 0x20 || bytes[pos] === 0x09 || bytes[pos] === 0x0a || bytes[pos] === 0x0d)
  ) {
    pos += 1;
  }
  return pos;
}

function matchesAsciiPrefix(bytes: Uint8Array, offset: number, prefix: string): boolean {
  if (offset + prefix.length > bytes.length) return false;
  for (let i = 0; i < prefix.length; i++) {
    if (bytes[offset + i] !== prefix.charCodeAt(i)) return false;
  }
  return true;
}

export async function extractLegacyDoc(bytes: Uint8Array): Promise<string> {
  if (bytes.length === 0) return '';

  // 1. Sniff disguised formats commonly saved with a .doc extension.
  if (isZipSignature(bytes)) {
    return extractOoxmlPackage(bytes, 'word/document.xml', false);
  }
  const textStart = sniffDisguisedTextOffset(bytes);
  if (matchesAsciiPrefix(bytes, textStart, '{\\rtf')) {
    return extractRtfText(textStart > 0 ? bytes.subarray(textStart) : bytes);
  }
  const headText = decodeHtmlXmlBytes(bytes.subarray(0, Math.min(bytes.length, 512)))
    .replace(/^\uFEFF/, '')
    .trimStart()
    .toLowerCase();
  if (
    headText.startsWith('<html') ||
    headText.startsWith('<!doctype') ||
    headText.startsWith('<w:worddocument') ||
    headText.startsWith('<?xml')
  ) {
    const decoded = decodeHtmlXmlBytes(bytes);
    const lowerDecoded = decoded.toLowerCase();
    if (
      lowerDecoded.includes('<w:worddocument') ||
      (headText.startsWith('<?xml') && lowerDecoded.includes('<w:t'))
    ) {
      const ooxml = normalizeExtracted(extractWordprocessingXml(decoded));
      if (ooxml) return ooxml;
    }
    return extractHtmlOrXmlText(bytes);
  }

  // 2. Real OLE2 / CFBF Word 97-2003 (.doc) binary document.
  if (!isCfbfSignature(bytes)) {
    throw new Error('不是有效的 Word (.doc) 文档 / Not a valid Word (.doc) document');
  }
  const cfbf = parseCfbf(bytes);
  const wordStream = cfbf.getStream('WordDocument');
  if (!wordStream || wordStream.length < 0x01aa) {
    throw new Error(
      'Word (.doc) 文档缺少有效的 WordDocument 流 / Word (.doc) is missing a valid WordDocument stream',
    );
  }

  const wIdent = readU16LE(wordStream, 0x0000);
  if (wIdent === 0xa5dc) {
    throw new Error(
      '不支持 Word 6.0/95 旧版格式，请另存为 .docx / Word 6.0/95 format is not supported; please save as .docx',
    );
  }
  if (wIdent !== 0xa5ec) {
    throw new Error(
      `不支持的旧版 Word (.doc) 格式标识 (0x${wIdent.toString(16)}) / Unsupported legacy Word (.doc) FIB signature (0x${wIdent.toString(16)})`,
    );
  }
  const flags = readU16LE(wordStream, 0x000a);
  if ((flags & 0x0100) !== 0) {
    throw new Error(
      '加密 Word (.doc) 文档，无法提取正文 / Encrypted Word (.doc) document cannot be extracted',
    );
  }

  const tableName = (flags & 0x0200) !== 0 ? '1Table' : '0Table';
  const tableStream = cfbf.getStream(tableName);
  if (!tableStream) {
    throw new Error(
      `Word (.doc) 文档缺少 ${tableName} 流 / Word (.doc) is missing ${tableName} stream`,
    );
  }

  const ccpText = readU32LE(wordStream, 0x004c);
  const fcClx = readU32LE(wordStream, 0x01a2);
  const lcbClx = readU32LE(wordStream, 0x01a6);
  if (ccpText === 0) return '';
  if (lcbClx === 0 || fcClx >= tableStream.length) {
    throw new Error(
      'Word (.doc) 文档缺少有效的 Clx 正文索引 / Word (.doc) is missing a valid Clx piece table',
    );
  }

  const clx = tableStream.subarray(fcClx, Math.min(tableStream.length, fcClx + lcbClx));
  let pcdtPos = -1;
  let pos = 0;
  while (pos < clx.length) {
    const clxt = clx[pos];
    if (clxt === 0x01) {
      if (pos + 3 > clx.length) break;
      const cbGrpprl = readU16LE(clx, pos + 1);
      pos += 3 + cbGrpprl;
    } else if (clxt === 0x02) {
      pcdtPos = pos;
      break;
    } else {
      break;
    }
  }
  if (pcdtPos < 0 || pcdtPos + 5 > clx.length) {
    throw new Error(
      'Word (.doc) 文档缺少 Pcdt 文本块表 / Word (.doc) is missing Pcdt piece descriptor table',
    );
  }

  const lcbPlcPcd = readU32LE(clx, pcdtPos + 1);
  const plcStart = pcdtPos + 5;
  const plcEnd = Math.min(clx.length, plcStart + lcbPlcPcd);
  const plc = clx.subarray(plcStart, plcEnd);
  if (plc.length < 16) return '';

  const pieceCount = Math.floor((plc.length - 4) / 12);
  const pcdBase = (pieceCount + 1) * 4;
  const cp1252Dec = new TextDecoder('windows-1252', { fatal: false });
  const utf16LeDec = new TextDecoder('utf-16le', { fatal: false });
  const chunks: string[] = [];
  let totalChars = 0;

  for (let i = 0; i < pieceCount && totalChars < MAX_EXTRACTED_CHARS; i++) {
    const cpStart = readU32LE(plc, i * 4);
    const cpEnd = readU32LE(plc, (i + 1) * 4);
    if (cpStart >= ccpText) break;
    const effectiveEnd = Math.min(cpEnd, ccpText);
    if (effectiveEnd <= cpStart) continue;
    const charCount = Math.min(effectiveEnd - cpStart, MAX_EXTRACTED_CHARS - totalChars);
    const pcdOff = pcdBase + i * 8;
    if (pcdOff + 8 > plc.length) break;
    const fcRaw = readU32LE(plc, pcdOff + 2);
    const isCompressed = (fcRaw & 0x40000000) !== 0;

    if (isCompressed) {
      const byteOff = (fcRaw & 0x3fffffff) >>> 1;
      if (byteOff >= wordStream.length) continue;
      const byteEnd = Math.min(wordStream.length, byteOff + charCount);
      const decoded = cp1252Dec.decode(wordStream.subarray(byteOff, byteEnd));
      chunks.push(decoded);
      totalChars += decoded.length;
    } else {
      const byteOff = fcRaw & 0x3fffffff;
      if (byteOff >= wordStream.length) continue;
      const byteEnd = Math.min(wordStream.length, byteOff + charCount * 2);
      const alignedEnd = byteOff + ((byteEnd - byteOff) & ~1);
      const decoded = utf16LeDec.decode(wordStream.subarray(byteOff, alignedEnd));
      chunks.push(decoded);
      totalChars += decoded.length;
    }
  }

  return cleanWordDocText(chunks.join(''));
}

const PPT_REC_SLIDE = 0x03ee;
const PPT_REC_SLIDE_PERSIST = 0x03f3;
const PPT_REC_MAIN_MASTER = 0x03f8;
const PPT_REC_PPDRAWING = 0x040c;
const PPT_REC_OFFICE_ART_CLIENT_TEXTBOX = 0xf00d;
const PPT_REC_TEXT_CHARS_ATOM = 0x0fa0;
const PPT_REC_TEXT_BYTES_ATOM = 0x0fa8;
const PPT_REC_CRYPT_SESSION_10 = 0x2f14;
const PPT_MAX_DEPTH = 32;

function cleanPptAtomText(raw: string): string {
  let out = '';
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if (code === 0x0d) {
      out += '\n';
      if (i + 1 < raw.length && raw.charCodeAt(i + 1) === 0x0a) i += 1;
    } else if (code === 0x0b || code === 0x0c || code === 0x0a) {
      out += '\n';
    } else if (code === 0x09) {
      out += '\t';
    } else if (code >= 0x20 && code !== 0xfffc) {
      out += raw[i];
    }
  }
  return out;
}

function formatPptSlideGroup(group: string[]): string {
  if (group.length <= 1) return group[0] ?? '';
  return group.map((text, idx) => `--- Slide ${idx + 1} ---\n${text}`).join('\n\n');
}

export async function extractLegacyPpt(bytes: Uint8Array): Promise<string> {
  if (bytes.length === 0) return '';

  const textStart = sniffDisguisedTextOffset(bytes);
  const trimmed = textStart > 0 ? bytes.subarray(textStart) : bytes;
  if (isZipSignature(trimmed)) {
    return extractOoxmlPackage(trimmed, '', true);
  }
  if (!isCfbfSignature(bytes)) {
    throw new Error(
      '不是有效的 PowerPoint (.ppt) 文档 / Not a valid PowerPoint (.ppt) document',
    );
  }

  const cfbf = parseCfbf(bytes);
  const pptStream = cfbf.getStream('PowerPoint Document');
  if (!pptStream) {
    if (cfbf.hasStream('EncryptedPackage') || cfbf.hasStream('EncryptedSummary')) {
      throw new Error(
        '加密 PowerPoint (.ppt) 文档，无法提取正文 / Encrypted PowerPoint (.ppt) document cannot be extracted',
      );
    }
    throw new Error(
      'PowerPoint (.ppt) 缺少 PowerPoint Document 流 / PowerPoint (.ppt) is missing PowerPoint Document stream',
    );
  }

  const utf16LeDec = new TextDecoder('utf-16le', { fatal: false });
  const cp1252Dec = new TextDecoder('windows-1252', { fatal: false });
  const slides: string[] = [];
  const fallbackSlides: string[] = [];
  let fallbackCur: string[] = [];
  let totalChars = 0;
  let sawEncryption = false;

  const pushAtomText = (bucket: string[] | null, decoded: string) => {
    const cleaned = cleanPptAtomText(decoded);
    if (!cleaned.trim() || totalChars >= MAX_EXTRACTED_CHARS) return;
    const remaining = MAX_EXTRACTED_CHARS - totalChars;
    const piece = cleaned.length > remaining ? cleaned.slice(0, remaining) : cleaned;
    (bucket ?? fallbackCur).push(piece);
    totalChars += piece.length;
  };

  const walkRecords = (
    start: number,
    end: number,
    depth: number,
    bucket: string[] | null,
  ) => {
    if (depth > PPT_MAX_DEPTH || totalChars >= MAX_EXTRACTED_CHARS) return;
    let pos = start;
    while (pos + 8 <= end && totalChars < MAX_EXTRACTED_CHARS) {
      const verInst = readU16LE(pptStream, pos);
      const recVer = verInst & 0x000f;
      const recType = readU16LE(pptStream, pos + 2);
      const recLen = readU32LE(pptStream, pos + 4);
      const payloadStart = pos + 8;
      const payloadEnd = Math.min(end, payloadStart + recLen);
      pos = payloadEnd;

      if (recType === PPT_REC_CRYPT_SESSION_10) {
        sawEncryption = true;
        continue;
      }
      // Skip slide master template placeholders ("Click to edit Master title style").
      if (recType === PPT_REC_MAIN_MASTER) {
        continue;
      }
      if (recType === PPT_REC_SLIDE) {
        const slideBucket: string[] = [];
        walkRecords(payloadStart, payloadEnd, depth + 1, slideBucket);
        const slideText = normalizeExtracted(slideBucket.join('\n'));
        if (slideText) {
          slides.push(slideText);
        }
        continue;
      }
      if (recType === PPT_REC_SLIDE_PERSIST && bucket === null) {
        const norm = normalizeExtracted(fallbackCur.join('\n'));
        if (norm) fallbackSlides.push(norm);
        fallbackCur = [];
        continue;
      }
      // Container record (recVer === 0xF), PPDrawing (0x040C), or OfficeArtClientTextbox (0xF00D) which carry recVer === 0x0.
      if (recVer === 0x0f || recType === PPT_REC_PPDRAWING || recType === PPT_REC_OFFICE_ART_CLIENT_TEXTBOX) {
        walkRecords(payloadStart, payloadEnd, depth + 1, bucket);
        continue;
      }
      if (recType === PPT_REC_TEXT_CHARS_ATOM) {
        const alignedEnd = payloadStart + ((payloadEnd - payloadStart) & ~1);
        pushAtomText(bucket, utf16LeDec.decode(pptStream.subarray(payloadStart, alignedEnd)));
      } else if (recType === PPT_REC_TEXT_BYTES_ATOM) {
        pushAtomText(bucket, cp1252Dec.decode(pptStream.subarray(payloadStart, payloadEnd)));
      }
    }
  };

  walkRecords(0, pptStream.length, 0, null);
  const fallbackTail = normalizeExtracted(fallbackCur.join('\n'));
  if (fallbackTail) fallbackSlides.push(fallbackTail);

  const parts: string[] = [];
  if (fallbackSlides.length > 0) parts.push(formatPptSlideGroup(fallbackSlides));
  if (slides.length > 0) parts.push(formatPptSlideGroup(slides));
  const normalized = normalizeExtracted(parts.join('\n\n'));
  if (!normalized) {
    if (sawEncryption || cfbf.hasStream('EncryptedSummary')) {
      throw new Error(
        '加密 PowerPoint (.ppt) 文档，无法提取正文 / Encrypted PowerPoint (.ppt) document cannot be extracted',
      );
    }
    throw new Error(
      '演示文稿 (.ppt) 中没有可提取的幻灯片正文 / Legacy presentation (.ppt) has no extractable slide text',
    );
  }
  return normalized;
}
