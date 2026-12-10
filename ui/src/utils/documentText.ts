/**
 * Office / PDF body-text extraction for the HarmonyOS and browser engines.
 * Desktop builds use the Rust extractor; this module keeps the same comparison rules:
 * accepted Word revisions, no headers/footers/images, and no write-back onto the original package.
 */
import { extractZipEntry, parseZipIndex } from '../api/zipXlsxWeb';

export type DocumentFormatId = 'docx' | 'odt' | 'pptx' | 'odp' | 'rtf' | 'pdf';
export type DocumentFormat = DocumentFormatId;

const MAX_DOC_DECOMPRESSED_BYTES = 48 * 1024 * 1024; // 48 MiB cumulative XML / PDF budget
const MAX_PDF_STREAM_BYTES = 16 * 1024 * 1024; // 16 MiB per PDF FlateDecode stream
const MAX_EXTRACTED_CHARS = 8_000_000;
const MAX_BFRANGE_SPAN = 65_536;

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

export function documentExtractionNote(kind: DocumentFormat, isEn = false): string {
  switch (kind) {
    case 'docx':
      return isEn
        ? 'Word body text extracted read-only (revisions accepted; headers, footers, and images are not included)'
        : '已提取 Word 正文（只读，按接受全部修订处理，不含页眉页脚与图片）';
    case 'pptx':
      return isEn
        ? 'PowerPoint slide text extracted read-only (pictures and layout are not included)'
        : '已提取演示文稿幻灯片正文（只读，不含图片与版式）';
    case 'odt':
      return isEn
        ? 'ODT body text extracted read-only (images are not included)'
        : '已提取 ODT 正文（只读，不含图片）';
    case 'odp':
      return isEn
        ? 'ODP slide text extracted read-only (images are not included)'
        : '已提取 ODP 幻灯片正文（只读，不含图片）';
    case 'rtf':
      return isEn
        ? 'RTF body text extracted read-only (images, headers, and footers are not included)'
        : '已提取 RTF 正文（只读，不含图片与页眉页脚）';
    case 'pdf':
      return isEn
        ? 'PDF text layer extracted read-only (images and layout are not included; scanned or encrypted files may not extract)'
        : '已提取 PDF 文本层（只读，不含图片与版式；扫描件或加密文件可能无法提取）';
  }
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
    let totalXmlBytes = 0;
    let totalChars = 0;
    const dec = new TextDecoder('utf-8');
    for (const rel of slides) {
      const slideBytes = await extractZipEntry(index, rel);
      totalXmlBytes += slideBytes.byteLength;
      if (totalXmlBytes > MAX_DOC_DECOMPRESSED_BYTES) {
        throw new Error(
          '演示文稿解压体积超出安全上限 (48 MB) / Presentation decompressed XML size exceeds safety limit (48 MB)',
        );
      }
      const slideText = extractWordprocessingXml(dec.decode(slideBytes));
      if (totalChars + slideText.length > MAX_EXTRACTED_CHARS) {
        parts.push(slideText.slice(0, Math.max(0, MAX_EXTRACTED_CHARS - totalChars)));
        totalChars = MAX_EXTRACTED_CHARS + 1;
        break;
      }
      parts.push(slideText);
      totalChars += slideText.length;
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
        'PDF 中没有可提取的文本层，可能是扫描件、已加密，或使用了尚未支持的字体编码。请改用十六进制对比，或另存为 DOCX。 / This PDF has no extractable text layer (it may be scanned, encrypted, or use an unsupported font encoding). Use Hex Compare or save as DOCX.',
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
  const cleaned = inner.replace(/^\uFEFF/, '');
  if (!cleaned.includes('<![CDATA[')) {
    return xmlUnescape(cleaned);
  }
  let out = '';
  let pos = 0;
  while (pos < cleaned.length) {
    const cdataStart = cleaned.indexOf('<![CDATA[', pos);
    if (cdataStart < 0) {
      out += xmlUnescape(cleaned.slice(pos));
      break;
    }
    if (cdataStart > pos) {
      out += xmlUnescape(cleaned.slice(pos, cdataStart));
    }
    const cdataEnd = cleaned.indexOf(']]>', cdataStart + 9);
    if (cdataEnd < 0) {
      out += cleaned.slice(cdataStart + 9);
      break;
    }
    out += cleaned.slice(cdataStart + 9, cdataEnd);
    pos = cdataEnd + 3;
  }
  return out;
}

/** Word / PowerPoint text. Deletions and <mc:Fallback> branches are dropped; insertions are kept. */
export function extractWordprocessingXml(xml: string): string {
  let rest = xml.replace(/^\uFEFF/, '');
  let out = '';
  let delDepth = 0;
  let fallbackDepth = 0;
  let cellDepth = 0;
  while (rest && out.length <= MAX_EXTRACTED_CHARS) {
    if (rest.startsWith('<!--')) {
      const end = rest.indexOf('-->');
      if (end < 0) break;
      rest = rest.slice(end + 3);
      continue;
    }
    if (rest.startsWith('<![CDATA[')) {
      const end = rest.indexOf(']]>');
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
    if (rest.startsWith('<![CDATA[', i)) {
      const end = rest.indexOf(']]>', i + 9);
      if (end < 0) return { inner: rest, after: '' };
      i = end + 2;
      continue;
    }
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
  while (rest && out.length <= MAX_EXTRACTED_CHARS) {
    if (rest.startsWith('<!--')) {
      const end = rest.indexOf('-->');
      if (end < 0) break;
      rest = rest.slice(end + 3);
      continue;
    }
    if (rest.startsWith('<![CDATA[')) {
      const end = rest.indexOf(']]>');
      const body = end < 0 ? rest.slice(9) : rest.slice(9, end);
      if (blockDepth > 0 && delDepth === 0) out += body;
      rest = end < 0 ? '' : rest.slice(end + 3);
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
  try {
    return new TextDecoder(label).decode(new Uint8Array(bytes));
  } catch {
    return new TextDecoder('windows-1252').decode(new Uint8Array(bytes));
  }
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
  const word = new TextDecoder('latin1').decode(data.subarray(start, i));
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
      const hex = new TextDecoder('latin1').decode(data.subarray(j + 1, j + 3));
      const byte = Number.parseInt(hex, 16);
      if (Number.isFinite(byte)) state.pending.push(byte);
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

/** Parses PDF `/ToUnicode` CMap `begincodespacerange`, `beginbfchar`, and `beginbfrange` sections. */
export function parseToUnicodeCMap(text: string): PdfToUnicodeCMap {
  const cmap = createEmptyCMap();
  // Strip PostScript/PDF comments so % inside CMap doesn't confuse scanners.
  const stripped = text.replace(/%[^\r\n]*/g, ' ');

  const csRe = /begincodespacerange\b([\s\S]*?)endcodespacerange\b/g;
  let m: RegExpExecArray | null;
  while ((m = csRe.exec(stripped))) {
    const pairRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let p: RegExpExecArray | null;
    while ((p = pairRe.exec(m[1]))) {
      const lo = hexToUint(p[1]);
      const hi = hexToUint(p[2]);
      if (lo && hi && lo.byteLen === hi.byteLen && lo.value <= hi.value) {
        cmap.codespaces.push({ lo: lo.value, hi: hi.value, byteLen: lo.byteLen });
        recordCMapCodeLength(cmap, lo.byteLen);
      }
    }
  }

  const bfCharRe = /beginbfchar\b([\s\S]*?)endbfchar\b/g;
  while ((m = bfCharRe.exec(stripped))) {
    const pairRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>/g;
    let p: RegExpExecArray | null;
    while ((p = pairRe.exec(m[1]))) {
      const src = hexToUint(p[1]);
      if (!src) continue;
      const dst = decodeUtf16BeHex(p[2]);
      addBfChar(cmap, src.byteLen, src.value, dst);
    }
  }

  const bfRangeRe = /beginbfrange\b([\s\S]*?)endbfrange\b/g;
  while ((m = bfRangeRe.exec(stripped))) {
    const body = m[1];
    // Matches both `<lo> <hi> <dstStart>` and `<lo> <hi> [<d1> <d2> ...]`
    const entryRe = /<([0-9A-Fa-f\s]+)>\s*<([0-9A-Fa-f\s]+)>\s*(?:\[([\s\S]*?)\]|<([0-9A-Fa-f\s]+)>)/g;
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
  }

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
  for (let i = 0; i < cmap.bfRanges.length; i++) {
    const r = cmap.bfRanges[i];
    if (r.byteLen === byteLen && code >= r.lo && code <= r.hi) {
      const delta = code - r.lo;
      const units = r.baseUnits.slice();
      units[units.length - 1] = (units[units.length - 1] + delta) & 0xffff;
      return utf16UnitsToString(units);
    }
  }
  return null;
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
  const csLengths = hasCodespaces
    ? Array.from(new Set(cmap.codespaces.map((c) => c.byteLen))).sort((a, b) => a - b)
    : [];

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
    return new TextDecoder('utf-16be').decode(bytes.subarray(2));
  }
  let printable = 0;
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i];
    if (b === 9 || b === 10 || b === 13 || (b >= 32 && b < 127) || b >= 0xa0) {
      printable += 1;
    }
  }
  if (printable < bytes.length * 0.6) return '';
  return new TextDecoder('latin1').decode(bytes);
}

function decodePdfHex(
  hex: string,
  activeFontCMap: PdfToUnicodeCMap | null | undefined,
  mergedCMap: PdfToUnicodeCMap,
): string {
  const bytes = hexToBytes(hex);
  if (bytes.length === 0) return '';
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return new TextDecoder('utf-16be').decode(bytes.subarray(2));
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
    return new TextDecoder('utf-16be').decode(bytes.subarray(2));
  }
  if (activeFontCMap && activeFontCMap.entryCount > 0) {
    const res = decodeBytesWithCMap(bytes, activeFontCMap);
    if (res.mapped > 0) return res.text;
  }
  return new TextDecoder('latin1').decode(bytes);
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
