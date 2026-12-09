/**
 * Office / PDF body-text extraction for the HarmonyOS and browser engines.
 * Desktop builds use the Rust extractor; this module keeps the same comparison rules:
 * accepted Word revisions, no headers/footers/images, and no write-back onto the original package.
 */
import { extractZipEntry, parseZipIndex } from '../api/zipXlsxWeb';

export type DocumentFormatId = 'docx' | 'odt' | 'pptx' | 'odp' | 'rtf' | 'pdf';

const DOCUMENT_EXT: Record<string, DocumentFormatId> = {
  docx: 'docx',
  docm: 'docx',
  dotx: 'docx',
  dotm: 'docx',
  odt: 'odt',
  ott: 'odt',
  pptx: 'pptx',
  pptm: 'pptx',
  potx: 'pptx',
  odp: 'odp',
  otp: 'odp',
  rtf: 'rtf',
  pdf: 'pdf',
};

export function documentKindFromPath(path: string): DocumentFormatId | null {
  const base = path.split(/[\\/]/).pop() || path;
  const dot = base.lastIndexOf('.');
  if (dot < 0) return null;
  return DOCUMENT_EXT[base.slice(dot + 1).toLowerCase()] ?? null;
}

export function isDocumentPath(path: string): boolean {
  return documentKindFromPath(path) != null;
}

export function plainExportName(path: string): string {
  const base = (path.split(/[\\/]/).pop() || 'document').replace(
    /\.(docx|docm|dotx|dotm|odt|ott|pptx|pptm|potx|odp|otp|rtf|pdf)$/i,
    '',
  );
  return `${base || 'document'}.txt`;
}

export async function extractDocumentFromBytes(
  fileName: string,
  bytes: Uint8Array,
): Promise<{ format: DocumentFormatId; text: string } | null> {
  const format = documentKindFromPath(fileName);
  if (!format) return null;
  let text = '';
  if (format === 'docx') {
    text = extractWordprocessingXml(await readZipText(bytes, 'word/document.xml'));
  } else if (format === 'pptx') {
    const index = parseZipIndex(bytes);
    const slides = index.entries
      .map((entry) => entry.relPath)
      .filter((rel) => /^ppt\/slides\/slide\d+\.xml$/i.test(rel))
      .sort((a, b) => slideNum(a) - slideNum(b));
    if (slides.length === 0) {
      throw new Error('演示文稿中没有幻灯片正文 / Presentation has no slide text');
    }
    const parts: string[] = [];
    for (const rel of slides) {
      const xml = new TextDecoder('utf-8').decode(await extractZipEntry(index, rel));
      parts.push(extractWordprocessingXml(xml));
    }
    text = parts.join('\n');
  } else if (format === 'odt' || format === 'odp') {
    text = extractOdfXml(await readZipText(bytes, 'content.xml'));
  } else if (format === 'rtf') {
    text = extractRtf(bytes);
  } else {
    text = await extractPdfText(bytes);
    if (!text.trim()) {
      throw new Error(
        'PDF 中没有可提取的文本层，可能是扫描件、已加密，或使用了尚未支持的中文编码。请在桌面版打开，或改用十六进制对比。 / This PDF has no extractable text layer. Open it in the desktop app or use Hex Compare.',
      );
    }
  }
  return { format, text: normalizeExtracted(text) };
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
  return new TextDecoder('utf-8').decode(await extractZipEntry(index, match.relPath));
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
      return Number.isFinite(code) ? String.fromCodePoint(code) : all;
    }
    if (ent.startsWith('#')) {
      const code = Number.parseInt(ent.slice(1), 10);
      return Number.isFinite(code) ? String.fromCodePoint(code) : all;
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

function splitTag(rest: string): { raw: string; after: string } | null {
  if (!rest.startsWith('<')) return null;
  let quote = '';
  for (let i = 1; i < rest.length; i++) {
    const ch = rest[i];
    if (quote) {
      if (ch === quote) quote = '';
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '>') {
      return { raw: rest.slice(1, i), after: rest.slice(i + 1) };
    }
  }
  return null;
}

function localName(tagBody: string): string {
  const name = (tagBody.trim().split(/\s+/)[0] || '').replace(/^\/+|\/+$/g, '');
  const colon = name.lastIndexOf(':');
  return colon >= 0 ? name.slice(colon + 1) : name;
}

function parseTag(raw: string): XmlTag {
  const trimmed = raw.trim();
  return {
    raw,
    local: localName(trimmed),
    closing: trimmed.startsWith('/'),
    selfClosing: trimmed.endsWith('/'),
  };
}

function trimTrailingSpaces(value: string): string {
  return value.replace(/ +$/g, '');
}

function plainInner(inner: string): string {
  const cdata = inner.indexOf('<![CDATA[');
  if (cdata >= 0) {
    const end = inner.indexOf(']]>', cdata);
    if (end >= 0) return inner.slice(cdata + 9, end);
  }
  return xmlUnescape(inner.replace(/^\uFEFF/, ''));
}

/** Word / PowerPoint text. Deletions are dropped and insertions are kept. */
export function extractWordprocessingXml(xml: string): string {
  let rest = xml.replace(/^\uFEFF/, '');
  let out = '';
  let delDepth = 0;
  let cellDepth = 0;
  while (rest) {
    if (rest.startsWith('<!--')) {
      const end = rest.indexOf('-->');
      if (end < 0) break;
      rest = rest.slice(end + 3);
      continue;
    }
    if (!rest.startsWith('<')) {
      const end = rest.indexOf('<');
      rest = end < 0 ? '' : rest.slice(end);
      continue;
    }
    const split = splitTag(rest);
    if (!split) break;
    rest = split.after;
    if (split.raw.startsWith('?') || split.raw.startsWith('!')) continue;
    const tag = parseTag(split.raw);
    if (tag.local === 'del') {
      if (tag.closing) delDepth = Math.max(0, delDepth - 1);
      else if (!tag.selfClosing) delDepth += 1;
      continue;
    }
    if (tag.local === 'tc' || tag.local === 'table-cell') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        if (delDepth === 0) out = `${trimTrailingSpaces(out)}\t`;
      } else if (!tag.selfClosing) cellDepth += 1;
      continue;
    }
    if (delDepth > 0) continue;
    if (tag.closing && (tag.local === 'tr' || tag.local === 'table-row')) {
      out = `${trimTrailingSpaces(out)}\n`;
      continue;
    }
    if (tag.closing && (tag.local === 'p' || tag.local === 'h')) {
      out += cellDepth > 0 ? ' ' : '\n';
      continue;
    }
    if (!tag.closing && (tag.local === 'tab' || tag.local === 'br' || tag.local === 'cr')) {
      out += tag.local === 'tab' ? '\t' : '\n';
      continue;
    }
    if (!tag.closing && tag.local === 't' && !tag.selfClosing) {
      const taken = takeUntilCloseT(rest);
      rest = taken.after;
      out += plainInner(taken.inner);
    }
  }
  return out;
}

function takeUntilCloseT(rest: string): { inner: string; after: string } {
  for (let i = 0; i + 1 < rest.length; i++) {
    if (rest[i] === '<' && rest[i + 1] === '/') {
      const split = splitTag(rest.slice(i));
      if (split && localName(split.raw.trim().replace(/^\//, '')) === 't') {
        return { inner: rest.slice(0, i), after: split.after };
      }
    }
  }
  return { inner: rest, after: '' };
}

export function extractOdfXml(xml: string): string {
  let rest = xml.replace(/^\uFEFF/, '');
  let out = '';
  let blockDepth = 0;
  let delDepth = 0;
  let cellDepth = 0;
  while (rest) {
    if (rest.startsWith('<!--')) {
      const end = rest.indexOf('-->');
      if (end < 0) break;
      rest = rest.slice(end + 3);
      continue;
    }
    if (!rest.startsWith('<')) {
      const end = rest.indexOf('<');
      const text = end < 0 ? rest : rest.slice(0, end);
      if (blockDepth > 0 && delDepth === 0) out += xmlUnescape(text);
      rest = end < 0 ? '' : rest.slice(end);
      continue;
    }
    const split = splitTag(rest);
    if (!split) break;
    rest = split.after;
    if (split.raw.startsWith('?') || split.raw.startsWith('!')) continue;
    const tag = parseTag(split.raw);
    if (tag.local === 'deletion' || tag.local === 'tracked-deletion') {
      if (tag.closing) delDepth = Math.max(0, delDepth - 1);
      else if (!tag.selfClosing) delDepth += 1;
      continue;
    }
    if (delDepth > 0) continue;
    if (tag.local === 'table-cell') {
      if (tag.closing) {
        cellDepth = Math.max(0, cellDepth - 1);
        out = `${trimTrailingSpaces(out)}\t`;
      } else if (!tag.selfClosing) cellDepth += 1;
      continue;
    }
    if (tag.closing && tag.local === 'table-row') {
      out = `${trimTrailingSpaces(out)}\n`;
      continue;
    }
    if (!tag.closing && (tag.local === 'p' || tag.local === 'h') && !tag.selfClosing) {
      blockDepth += 1;
      continue;
    }
    if (tag.closing && (tag.local === 'p' || tag.local === 'h')) {
      blockDepth = Math.max(0, blockDepth - 1);
      out += cellDepth > 0 ? ' ' : '\n';
      continue;
    }
    if (!tag.closing && tag.local === 'tab') {
      out += '\t';
      continue;
    }
    if (!tag.closing && tag.local === 'line-break') {
      out += '\n';
      continue;
    }
    if (!tag.closing && tag.local === 's') {
      const match = /text:c="(\d+)"/.exec(tag.raw) || /c="(\d+)"/.exec(tag.raw);
      const count = Math.min(200, Math.max(1, match ? Number(match[1]) : 1));
      out += ' '.repeat(count);
    }
  }
  return out;
}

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
  'field',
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
  try {
    return new TextDecoder(label).decode(new Uint8Array(bytes));
  } catch {
    return new TextDecoder('windows-1252').decode(new Uint8Array(bytes));
  }
}

export function extractRtf(data: Uint8Array): string {
  if (data.length < 5 || data[0] !== 0x7b || data[1] !== 0x5c) {
    throw new Error('不是有效的 RTF / Not a valid RTF document');
  }
  const cp = rtfCodepage(data);
  let out = '';
  let pending: number[] = [];
  const stack: Array<{ skip: boolean; uc: number }> = [];
  let skipping = false;
  let uc = 1;
  const flush = () => {
    if (pending.length === 0) return;
    out += decodeBytes(pending, cp);
    pending.length = 0;
  };
  let i = 0;
  while (i < data.length) {
    const b = data[i];
    if (b === 0x5c) {
      const consumed = consumeRtfControl(data, i, skipping, uc, pending, () => {
        flush();
      }, (ch) => {
        out += ch;
      });
      i = consumed.index;
      uc = consumed.uc;
      pending = consumed.pending;
      continue;
    }
    if (b === 0x7b) {
      stack.push({ skip: skipping, uc });
      i += 1;
      if (peekSkipGroup(data, i)) skipping = true;
      continue;
    }
    if (b === 0x7d) {
      const prev = stack.pop();
      if (prev) {
        skipping = prev.skip;
        uc = prev.uc;
      }
      i += 1;
      continue;
    }
    if (b === 0x0d || b === 0x0a) {
      i += 1;
      continue;
    }
    if (!skipping) pending.push(b);
    i += 1;
  }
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
  while (i < data.length && data[i] >= 65 && ((data[i] <= 90) || (data[i] >= 97 && data[i] <= 122))) i += 1;
  const word = new TextDecoder('latin1').decode(data.subarray(start, i));
  return RTF_SKIP.has(word);
}

function consumeRtfControl(
  data: Uint8Array,
  index: number,
  skipping: boolean,
  uc: number,
  pending: number[],
  flush: () => void,
  pushChar: (ch: string) => void,
): { index: number; uc: number; pending: number[] } {
  let j = index + 1;
  if (j >= data.length) return { index: data.length, uc, pending };
  const sym = data[j];
  if (sym === 0x27) {
    if (j + 2 >= data.length) return { index: data.length, uc, pending };
    if (!skipping) {
      const hex = new TextDecoder('latin1').decode(data.subarray(j + 1, j + 3));
      const byte = Number.parseInt(hex, 16);
      if (Number.isFinite(byte)) pending.push(byte);
    }
    return { index: j + 3, uc, pending };
  }
  const isLetter = (n: number) => (n >= 65 && n <= 90) || (n >= 97 && n <= 122);
  if (!isLetter(sym)) {
    if (!skipping) {
      if (sym === 0x5c || sym === 0x7b || sym === 0x7d) pending.push(sym);
      else if (sym === 0x7e) {
        flush();
        pushChar('\u00a0');
      } else if (sym === 0x2d || sym === 0x5f) {
        flush();
        pushChar('-');
      }
    }
    return { index: j + 1, uc, pending };
  }
  const start = j;
  while (j < data.length && isLetter(data[j])) j += 1;
  const word = new TextDecoder('latin1').decode(data.subarray(start, j));
  let negative = false;
  if (j < data.length && data[j] === 0x2d) {
    negative = true;
    j += 1;
  }
  const numStart = j;
  while (j < data.length && data[j] >= 48 && data[j] <= 57) j += 1;
  const hasNum = negative || j > numStart;
  let number = j > numStart ? Number.parseInt(new TextDecoder('latin1').decode(data.subarray(numStart, j)), 10) : 0;
  if (negative) number = -number;
  if (j < data.length && data[j] === 32) j += 1;
  if (word === 'bin') {
    const n = Math.max(0, number);
    return { index: Math.min(data.length, j + n), uc, pending };
  }
  if (word === 'uc' && hasNum) return { index: j, uc: Math.max(0, number), pending };
  if (skipping) return { index: j, uc, pending };
  if (word === 'par' || word === 'line' || word === 'row') {
    flush();
    pushChar('\n');
  } else if (word === 'tab') {
    flush();
    pushChar('\t');
  } else if (word === 'u' && hasNum) {
    flush();
    const code = number < 0 ? number + 65536 : number;
    if (code >= 0 && code <= 0x10ffff) pushChar(String.fromCodePoint(code));
    let skipped = 0;
    while (skipped < uc && j < data.length) {
      j += 1;
      skipped += 1;
    }
    return { index: j, uc, pending };
  }
  return { index: j, uc, pending };
}

/** Best-effort PDF text layer for uncompressed and FlateDecode content streams. */
export async function extractPdfText(bytes: Uint8Array): Promise<string> {
  const direct = collectPdfText(bytes);
  if (direct.trim()) return direct;
  if (typeof DecompressionStream === 'undefined') return '';
  const latin = new TextDecoder('latin1').decode(bytes);
  const parts: string[] = [];
  const marker = /\/FlateDecode[\s\S]{0,240}?stream\r?\n/g;
  let match: RegExpExecArray | null;
  while ((match = marker.exec(latin))) {
    const start = match.index + match[0].length;
    const end = latin.indexOf('endstream', start);
    if (end < 0) continue;
    const slice = bytes.subarray(start, end);
    try {
      const inflated = await inflateZlib(slice);
      parts.push(collectPdfText(inflated));
    } catch {
      // Skip undecodable streams. The caller reports an empty text layer.
    }
  }
  return parts.join('\n');
}

function collectPdfText(bytes: Uint8Array): string {
  const latin = new TextDecoder('latin1').decode(bytes);
  const parts: string[] = [];
  const pattern = /\((?:\\.|[^\\)])*\)\s*Tj|<([0-9A-Fa-f\s]+)>\s*Tj|\[(.*?)\]\s*TJ/gs;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(latin))) {
    if (match[1]) {
      const decoded = decodePdfHex(match[1]);
      if (decoded) parts.push(decoded);
    } else if (match[2] != null && match[0].trimEnd().endsWith('TJ')) {
      const inner = match[2];
      const literals = /\((?:\\.|[^\\)])*\)|<([0-9A-Fa-f\s]+)>/g;
      let piece: RegExpExecArray | null;
      let line = '';
      while ((piece = literals.exec(inner))) {
        line += piece[1] ? decodePdfHex(piece[1]) : decodePdfLiteral(piece[0]);
      }
      if (line) parts.push(line);
    } else {
      parts.push(decodePdfLiteral(match[0]));
    }
  }
  return parts.join('\n');
}

function decodePdfLiteral(token: string): string {
  const start = token.indexOf('(');
  const end = token.lastIndexOf(')');
  if (start < 0 || end <= start) return '';
  let raw = token.slice(start + 1, end);
  raw = raw
    .replace(/\\n/g, '\n')
    .replace(/\\r/g, '\n')
    .replace(/\\t/g, '\t')
    .replace(/\\\(/g, '(')
    .replace(/\\\)/g, ')')
    .replace(/\\\\/g, '\\');
  return raw;
}

function decodePdfHex(hex: string): string {
  const clean = hex.replace(/\s+/g, '');
  if (clean.length < 4 || clean.length % 2 !== 0) return '';
  const bytes = new Uint8Array(clean.length / 2);
  for (let i = 0; i < bytes.length; i++) {
    bytes[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return new TextDecoder('utf-16be').decode(bytes.subarray(2));
  }
  let printable = 0;
  for (const b of bytes) {
    if (b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127)) printable += 1;
  }
  if (printable < bytes.length * 0.6) return '';
  return new TextDecoder('latin1').decode(bytes);
}

async function inflateZlib(payload: Uint8Array): Promise<Uint8Array> {
  // A fresh ArrayBuffer is a BlobPart. A Uint8Array parameter is Uint8Array<ArrayBufferLike>
  // and is rejected by the DOM lib used in `vue-tsc`.
  const copy = new ArrayBuffer(payload.byteLength);
  new Uint8Array(copy).set(payload);
  const stream = new Blob([copy]).stream().pipeThrough(new DecompressionStream('deflate'));
  const buf = await new Response(stream).arrayBuffer();
  return new Uint8Array(buf);
}
