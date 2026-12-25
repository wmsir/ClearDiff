/**
 * Zero-dependency, zip-bomb-hardened ZIP & Excel (.xlsx / .xlsm) parser for HarmonyOS PC & Web.
 * Uses Web standard `DecompressionStream('deflate-raw')` and `DOMParser` (purely offline).
 */

const MAX_ZIP_ENTRIES = 10_000;
const MAX_ZIP_ENTRY_BYTES = 16 * 1024 * 1024; // 16 MiB per entry
const MAX_ZIP_TOTAL_BYTES = 64 * 1024 * 1024; // 64 MiB cumulative cap per archive
const MAX_XLSX_ROWS = 100_000;
const MAX_XLSX_COLS = 512;

export interface ZipEntryMeta {
  relPath: string;
  isDir: boolean;
  size: number;
  compressedSize: number;
  crc32: number;
  modifiedMs: number;
  method: number;
  localHeaderOffset: number;
}

export interface ZipArchiveIndex {
  raw: Uint8Array;
  entries: ZipEntryMeta[];
  byPath: Map<string, ZipEntryMeta>;
}

export interface ParsedXlsxSheet {
  sheetNames: string[];
  activeSheet: string;
  rows: string[][];
}

export function isZipArchivePath(path: string): boolean {
  const clean = path.trim();
  if (!clean || clean.includes('!/')) return false;
  return /\.(zip|jar|war|ear|apk|aar|hap|app|nupkg|vsix|whl)$/i.test(clean);
}

export function isXlsxPath(path: string): boolean {
  return /\.(xlsx|xlsm)$/i.test(path.trim());
}

function readU16(view: DataView, off: number): number {
  return view.getUint16(off, true);
}

function readU32(view: DataView, off: number): number {
  return view.getUint32(off, true);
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

function normalizeZipRelPath(raw: string): string | null {
  const normalized = raw.replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
  if (!normalized || normalized.includes('\0')) return null;
  const segs = normalized.split('/');
  for (const seg of segs) {
    if (!seg || seg === '.' || seg === '..') return null;
  }
  return segs.join('/');
}

function decodeZipFilename(bytes: Uint8Array, utf8Flag: boolean): string {
  if (utf8Flag) {
    try {
      return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
    } catch {
      // fall through to byte fallback
    }
  } else {
    try {
      return new TextDecoder('gb18030', { fatal: false }).decode(bytes);
    } catch {
      try {
        return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
      } catch {
        // fall through to byte fallback
      }
    }
  }
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
  return out;
}

export function parseZipIndex(raw: Uint8Array): ZipArchiveIndex {
  const len = raw.byteLength;
  if (len < 22) {
    throw new Error('无效的 ZIP 压缩包（文件过小）/ Invalid ZIP archive');
  }
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);

  // Locate End of Central Directory (0x06054b50) within trailing 65557 bytes
  const minPos = Math.max(0, len - 65557);
  let eocdPos = -1;
  for (let i = len - 22; i >= minPos; i--) {
    if (
      raw[i] === 0x50 &&
      raw[i + 1] === 0x4b &&
      raw[i + 2] === 0x05 &&
      raw[i + 3] === 0x06
    ) {
      const commentLen = readU16(view, i + 20);
      if (i + 22 + commentLen <= len) {
        eocdPos = i;
        break;
      }
    }
  }
  if (eocdPos < 0) {
    throw new Error('无效的 ZIP 压缩包（未找到目录尾签名）/ Invalid ZIP archive (EOCD not found)');
  }

  const totalEntries = readU16(view, eocdPos + 10);
  const cdSize = readU32(view, eocdPos + 12);
  const cdOffset = readU32(view, eocdPos + 16);

  if (totalEntries > MAX_ZIP_ENTRIES) {
    throw new Error(
      `压缩包条目数 (${totalEntries}) 超出安全上限 (${MAX_ZIP_ENTRIES}) / Archive entry count (${totalEntries}) exceeds safety limit (${MAX_ZIP_ENTRIES})`,
    );
  }
  if (cdOffset + cdSize > len) {
    throw new Error('ZIP 中央目录偏移越界 / ZIP central directory out of bounds');
  }

  const entries: ZipEntryMeta[] = [];
  const byPath = new Map<string, ZipEntryMeta>();
  let pos = cdOffset;
  let totalUncompressed = 0;

  for (let idx = 0; idx < totalEntries && pos + 46 <= cdOffset + cdSize; idx++) {
    const sig = readU32(view, pos);
    if (sig !== 0x02014b50) break;

    const flags = readU16(view, pos + 8);
    const method = readU16(view, pos + 10);
    const dosTime = readU16(view, pos + 12);
    const dosDate = readU16(view, pos + 14);
    const crc32 = readU32(view, pos + 16);
    const compressedSize = readU32(view, pos + 20);
    const uncompressedSize = readU32(view, pos + 24);
    const nameLen = readU16(view, pos + 28);
    const extraLen = readU16(view, pos + 30);
    const commentLen = readU16(view, pos + 32);
    const localHeaderOffset = readU32(view, pos + 42);

    const nextPos = pos + 46 + nameLen + extraLen + commentLen;
    if (nextPos > len) break;

    const nameBytes = raw.subarray(pos + 46, pos + 46 + nameLen);
    const rawName = decodeZipFilename(nameBytes, (flags & 0x0800) !== 0);
    const isDir = rawName.endsWith('/') || rawName.endsWith('\\');
    const relPath = normalizeZipRelPath(rawName);
    pos = nextPos;

    if (!relPath) continue;
    if (!isDir) {
      totalUncompressed += uncompressedSize;
      if (totalUncompressed > MAX_ZIP_TOTAL_BYTES) {
        const limitMb = Math.round(MAX_ZIP_TOTAL_BYTES / (1024 * 1024));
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

  return { raw, entries, byPath };
}

async function inflateRawBounded(compressed: Uint8Array, maxBytes: number): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('当前运行环境不支持 deflate-raw 流解压 / Current runtime does not support deflate-raw stream decompression');
  }
  const ds = new DecompressionStream('deflate-raw');
  const writer = ds.writable.getWriter();
  const reader = ds.readable.getReader();

  const copyBuf = new Uint8Array(compressed.byteLength);
  copyBuf.set(compressed);
  const writePromise = writer.write(copyBuf).then(() => writer.close());
  // Prevent unhandled rejection if reader cancels early (e.g., zip bomb abort).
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
            `压缩包单文件解压大小超出安全上限 (${limitMb} MB) / Archive entry uncompressed size exceeds safety limit (${limitMb} MB)`,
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

export async function extractZipEntry(index: ZipArchiveIndex, relPath: string): Promise<Uint8Array> {
  const cleanRel = normalizeZipRelPath(relPath);
  if (!cleanRel) throw new Error(`非法压缩包内路径 / Invalid archive entry path: ${relPath}`);
  const meta = index.byPath.get(cleanRel);
  if (!meta) throw new Error(`压缩包内未找到条目 / Archive entry not found: ${cleanRel}`);
  if (meta.isDir) return new Uint8Array();
  if (meta.size > MAX_ZIP_ENTRY_BYTES) {
    const limitMb = Math.round(MAX_ZIP_ENTRY_BYTES / (1024 * 1024));
    throw new Error(
      `压缩包条目超过单文件大小上限 (${limitMb} MB) / Archive entry exceeds per-file size limit (${limitMb} MB): ${cleanRel}`,
    );
  }

  const raw = index.raw;
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const off = meta.localHeaderOffset;
  if (off + 30 > raw.byteLength || readU32(view, off) !== 0x04034b50) {
    throw new Error(`ZIP 本地文件头损坏 / Corrupted ZIP local file header: ${cleanRel}`);
  }
  const localNameLen = readU16(view, off + 26);
  const localExtraLen = readU16(view, off + 28);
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
    return inflateRawBounded(payload, MAX_ZIP_ENTRY_BYTES);
  }
  throw new Error(
    `不支持的 ZIP 压缩算法 (method=${meta.method}) / Unsupported ZIP compression method (method=${meta.method}): ${cleanRel}`,
  );
}

// ---------- Excel (.xlsx / .xlsm) Workbook Reader ----------

function colLettersToIndex(ref: string): number {
  let idx = 0;
  for (let i = 0; i < ref.length; i++) {
    const c = ref.charCodeAt(i);
    if (c >= 65 && c <= 90) {
      idx = idx * 26 + (c - 64);
    } else if (c >= 97 && c <= 122) {
      idx = idx * 26 + (c - 96);
    } else {
      break;
    }
  }
  return idx > 0 ? idx - 1 : -1;
}

function parseXmlDocument(xmlText: string): Document {
  const parser = new DOMParser();
  const doc = parser.parseFromString(xmlText, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length > 0) {
    throw new Error('Excel 工作簿 XML 解析失败 / Failed to parse XLSX XML');
  }
  return doc;
}

function isElementLocalName(el: Element, localName: string): boolean {
  return el.localName === localName || el.nodeName === localName || el.nodeName.endsWith(`:${localName}`);
}

function getElementsByLocalName(root: Document | Element, localName: string): Element[] {
  const out: Element[] = [];
  const all = root.getElementsByTagName('*');
  for (let i = 0; i < all.length; i++) {
    const el = all[i];
    if (isElementLocalName(el, localName)) {
      out.push(el);
    }
  }
  return out;
}

function extractTextIgnoringPhonetic(root: Element): string {
  // Fast direct-child traversal avoids allocating live `getElementsByTagName('*')` HTMLCollections
  // for every single <si> or inlineStr cell in large workbooks.
  const children = root.children;
  if (children.length === 0) return root.textContent ?? '';
  let joined = '';
  let foundT = false;
  for (let i = 0; i < children.length; i++) {
    const child = children[i];
    if (isElementLocalName(child, 'rPh')) continue;
    if (isElementLocalName(child, 't')) {
      foundT = true;
      joined += child.textContent ?? '';
    } else if (isElementLocalName(child, 'r') || isElementLocalName(child, 'is')) {
      const sub = child.children;
      for (let j = 0; j < sub.length; j++) {
        const sc = sub[j];
        if (isElementLocalName(sc, 'rPh')) continue;
        if (isElementLocalName(sc, 't')) {
          foundT = true;
          joined += sc.textContent ?? '';
        } else if (isElementLocalName(sc, 'r')) {
          const grand = sc.children;
          for (let k = 0; k < grand.length; k++) {
            if (isElementLocalName(grand[k], 't')) {
              foundT = true;
              joined += grand[k].textContent ?? '';
            }
          }
        }
      }
    }
  }
  return foundT ? joined : (root.textContent ?? '');
}

function parseSharedStringsXml(xmlText: string): string[] {
  const sstDoc = parseXmlDocument(xmlText);
  const sharedStrings: string[] = [];
  const root = sstDoc.documentElement;
  if (root && isElementLocalName(root, 'sst')) {
    const kids = root.children;
    for (let i = 0; i < kids.length; i++) {
      if (isElementLocalName(kids[i], 'si')) {
        sharedStrings.push(extractTextIgnoringPhonetic(kids[i]));
      }
    }
    return sharedStrings;
  }
  for (const si of getElementsByLocalName(sstDoc, 'si')) {
    sharedStrings.push(extractTextIgnoringPhonetic(si));
  }
  return sharedStrings;
}

function resolveXlsxRelTarget(target: string): string {
  const raw = target.replace(/\\/g, '/').trim();
  const isAbs = raw.startsWith('/');
  const stripped = raw.replace(/^\/+/, '');
  const out: string[] = isAbs || stripped.startsWith('xl/') ? [] : ['xl'];
  for (const seg of stripped.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') {
      if (out.length > 0) out.pop();
      continue;
    }
    out.push(seg);
  }
  return out.join('/');
}

type ExcelDateKind = 'date' | 'time' | 'datetime' | 'elapsed';

// Built-in IDs per ECMA-376 §18.8.30 (+ East Asian 27-36 / 50-58; in zh-CN 32-35 & 55-56 are time formats)
const BUILTIN_DATE_IDS = new Set([14, 15, 16, 17, 27, 28, 29, 30, 31, 36, 50, 51, 52, 53, 54, 57, 58]);
const BUILTIN_TIME_IDS = new Set([18, 19, 20, 21, 32, 33, 34, 35, 45, 47, 55, 56]);
const BUILTIN_ELAPSED_IDS = new Set([46]);
const BUILTIN_DATETIME_IDS = new Set([22]);

function classifyExcelFormatCode(formatCode: string): ExcelDateKind | null {
  // Only the first (positive) section matters for date detection
  const firstSection = formatCode.split(';')[0] ?? '';
  // Elapsed-time tokens like [h]:mm:ss / [mm]:ss / [ss] must be detected before brackets are stripped
  if (/\[(?:h+|m+|s+)\]/i.test(firstSection)) return 'elapsed';
  // Replace (not delete) literals so neighbouring tokens don't glue together: m"月"d"日" -> m d
  const cleaned = firstSection
    .replace(/"[^"]*"/g, ' ')
    .replace(/\\./g, ' ')
    .replace(/\[[^\]]*\]/g, ' ')
    .replace(/[_*]./g, ' ')
    .toLowerCase()
    .replace(/general/g, ' ');
  if (!cleaned.trim()) return null;
  const hasAmPm = /am\/pm|a\/p/.test(cleaned);
  const core = cleaned.replace(/am\/pm|a\/p/g, ' ');
  const hasDate = /[dy年月日]|mmm|e(?![+-])/.test(core) || /m\s*[/\-.]|[/\-.]\s*m/.test(core);
  const hasTime = hasAmPm || /[hs时分秒]|上午|下午/.test(core);
  if (hasDate && hasTime) return 'datetime';
  if (hasDate) return 'date';
  if (hasTime) return 'time';
  return null;
}

function classifyNumFmtId(numFmtId: number, customFormats: Map<number, string>): ExcelDateKind | null {
  const customCode = customFormats.get(numFmtId);
  if (customCode) return classifyExcelFormatCode(customCode);
  if (BUILTIN_DATETIME_IDS.has(numFmtId)) return 'datetime';
  if (BUILTIN_DATE_IDS.has(numFmtId)) return 'date';
  if (BUILTIN_TIME_IDS.has(numFmtId)) return 'time';
  if (BUILTIN_ELAPSED_IDS.has(numFmtId)) return 'elapsed';
  return null;
}

function pad2(n: number): string {
  return n < 10 ? `0${n}` : String(n);
}

function formatExcelSerial(serial: number, kind: ExcelDateKind, date1904: boolean): string | null {
  if (!Number.isFinite(serial)) return null;
  if (kind === 'elapsed') {
    const neg = serial < 0;
    const total = Math.round(Math.abs(serial) * 86400);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    return `${neg ? '-' : ''}${pad2(h)}:${pad2(m)}:${pad2(s)}`;
  }
  if (serial < 0) return null;
  if (kind !== 'time' && serial > 2958466) return null;

  let wholeDays = Math.floor(serial);
  let secs = Math.round((serial - wholeDays) * 86400);
  if (secs >= 86400) {
    wholeDays += 1;
    secs -= 86400;
  }

  const hh = Math.floor(secs / 3600);
  const mm = Math.floor((secs % 3600) / 60);
  const ss = secs % 60;
  const timeStr = `${pad2(hh)}:${pad2(mm)}:${pad2(ss)}`;
  // Pure time values (0 < serial < 1) styled as date are really times of day
  if (kind === 'time' || (serial > 0 && serial < 1)) {
    return timeStr;
  }

  let dateStr: string;
  if (!date1904 && wholeDays === 60) {
    // Excel's fictitious 1900-02-29 (Lotus 1-2-3 leap-year bug) — keep it distinct from 1900-02-28
    dateStr = '1900-02-29';
  } else if (!date1904 && wholeDays === 0) {
    dateStr = '1900-01-00';
  } else {
    let epochMs: number;
    if (date1904) {
      epochMs = Date.UTC(1904, 0, 1) + wholeDays * 86400000;
    } else if (wholeDays > 60) {
      epochMs = Date.UTC(1899, 11, 30) + wholeDays * 86400000;
    } else {
      epochMs = Date.UTC(1899, 11, 31) + wholeDays * 86400000;
    }
    const dt = new Date(epochMs);
    if (Number.isNaN(dt.getTime())) return null;
    dateStr = `${dt.getUTCFullYear()}-${pad2(dt.getUTCMonth() + 1)}-${pad2(dt.getUTCDate())}`;
  }
  if (kind === 'datetime') {
    return `${dateStr} ${timeStr}`;
  }
  return dateStr;
}

export async function parseXlsxSheet(
  bytes: Uint8Array,
  requestedSheet?: string | null,
): Promise<ParsedXlsxSheet> {
  const zip = parseZipIndex(bytes);
  const dec = new TextDecoder('utf-8', { fatal: false });

  // 1. Parse xl/workbook.xml & xl/_rels/workbook.xml.rels
  const sheetTargets = new Map<string, string>();
  const sheetNames: string[] = [];
  let date1904 = false;

  if (zip.byPath.has('xl/workbook.xml')) {
    const relMap = new Map<string, string>();
    if (zip.byPath.has('xl/_rels/workbook.xml.rels')) {
      const relBytes = await extractZipEntry(zip, 'xl/_rels/workbook.xml.rels');
      const relDoc = parseXmlDocument(dec.decode(relBytes));
      for (const rel of getElementsByLocalName(relDoc, 'Relationship')) {
        const id = rel.getAttribute('Id') || '';
        const target = rel.getAttribute('Target') || '';
        if (id && target) relMap.set(id, resolveXlsxRelTarget(target));
      }
    }
    const wbBytes = await extractZipEntry(zip, 'xl/workbook.xml');
    const wbDoc = parseXmlDocument(dec.decode(wbBytes));
    for (const pr of getElementsByLocalName(wbDoc, 'workbookPr')) {
      const attr = (pr.getAttribute('date1904') || '').trim().toLowerCase();
      if (attr === '1' || attr === 'true') {
        date1904 = true;
      }
    }
    let sheetIdx = 1;
    for (const sh of getElementsByLocalName(wbDoc, 'sheet')) {
      const name = (sh.getAttribute('name') || `Sheet${sheetIdx}`).trim();
      const rId =
        sh.getAttribute('r:id') ||
        sh.getAttributeNS('http://schemas.openxmlformats.org/officeDocument/2006/relationships', 'id') ||
        '';
      const target = relMap.get(rId) || `xl/worksheets/sheet${sheetIdx}.xml`;
      sheetNames.push(name);
      sheetTargets.set(name, target);
      sheetIdx++;
    }
  }

  if (sheetNames.length === 0) {
    // Fallback: locate any xl/worksheets/sheet*.xml
    const fallbackSheets = zip.entries
      .filter((e) => !e.isDir && /^xl\/worksheets\/sheet\d+\.xml$/i.test(e.relPath))
      .sort((a, b) => a.relPath.localeCompare(b.relPath));
    fallbackSheets.forEach((e, i) => {
      const name = `Sheet${i + 1}`;
      sheetNames.push(name);
      sheetTargets.set(name, e.relPath);
    });
  }

  if (sheetNames.length === 0) {
    throw new Error('未在 Excel 工作簿中找到有效工作表 / No worksheets found in XLSX workbook');
  }

  const activeSheet =
    requestedSheet && sheetTargets.has(requestedSheet) ? requestedSheet : sheetNames[0];
  const targetPath = sheetTargets.get(activeSheet)!;

  // 2. Parse optional xl/styles.xml for Excel date/time number formats
  const styleDateKinds: Array<ExcelDateKind | null> = [];
  if (zip.byPath.has('xl/styles.xml')) {
    try {
      const stBytes = await extractZipEntry(zip, 'xl/styles.xml');
      const stDoc = parseXmlDocument(dec.decode(stBytes));
      const customFormats = new Map<number, string>();
      for (const nf of getElementsByLocalName(stDoc, 'numFmt')) {
        const id = Number(nf.getAttribute('numFmtId') ?? '');
        const code = nf.getAttribute('formatCode') ?? '';
        if (Number.isInteger(id) && code) customFormats.set(id, code);
      }
      const cellXfsList = getElementsByLocalName(stDoc, 'cellXfs');
      if (cellXfsList.length > 0) {
        const xfRoot = cellXfsList[0];
        for (let i = 0; i < xfRoot.children.length; i++) {
          const child = xfRoot.children[i];
          if (child.localName === 'xf' || child.nodeName === 'xf' || child.nodeName.endsWith(':xf')) {
            const numFmtId = Number(child.getAttribute('numFmtId') ?? '0');
            styleDateKinds.push(Number.isInteger(numFmtId) ? classifyNumFmtId(numFmtId, customFormats) : null);
          }
        }
      }
    } catch {
      // Malformed styles.xml should never break raw worksheet reading
    }
  }

  // 3. Parse optional xl/sharedStrings.xml (ignoring <rPh> CJK phonetic ruby runs)
  let sharedStrings: string[] = [];
  if (zip.byPath.has('xl/sharedStrings.xml')) {
    const sstBytes = await extractZipEntry(zip, 'xl/sharedStrings.xml');
    sharedStrings = parseSharedStringsXml(dec.decode(sstBytes));
  }

  // 4. Parse target worksheet XML via direct `.children` traversal (zero nested `*` scans)
  const wsBytes = await extractZipEntry(zip, targetPath);
  const wsDoc = parseXmlDocument(dec.decode(wsBytes));
  let sheetDataEl: Element | null = null;
  const wsRoot = wsDoc.documentElement;
  if (wsRoot) {
    for (let i = 0; i < wsRoot.children.length; i++) {
      if (isElementLocalName(wsRoot.children[i], 'sheetData')) {
        sheetDataEl = wsRoot.children[i];
        break;
      }
    }
  }
  const rowSource: HTMLCollection | Element[] = sheetDataEl
    ? sheetDataEl.children
    : getElementsByLocalName(wsDoc, 'row');
  const rows: string[][] = [];
  let maxCols = 0;

  for (let rIdx = 0; rIdx < rowSource.length && rows.length < MAX_XLSX_ROWS; rIdx++) {
    const rowEl = rowSource[rIdx];
    if (sheetDataEl && !isElementLocalName(rowEl, 'row')) continue;
    const rowVals: string[] = [];
    const cellEls = rowEl.children;
    for (let cIdx = 0; cIdx < cellEls.length; cIdx++) {
      const c = cellEls[cIdx];
      if (!isElementLocalName(c, 'c')) continue;
      const refAttr = c.getAttribute('r') || '';
      const colIndex = refAttr ? colLettersToIndex(refAttr) : rowVals.length;
      if (colIndex < 0 || colIndex >= MAX_XLSX_COLS) continue;

      const cellType = (c.getAttribute('t') || '').trim();
      let val = '';
      if (cellType === 'inlineStr') {
        val = extractTextIgnoringPhonetic(c);
      } else {
        let rawVal = '';
        const cKids = c.children;
        for (let k = 0; k < cKids.length; k++) {
          if (isElementLocalName(cKids[k], 'v')) {
            rawVal = cKids[k].textContent ?? '';
            break;
          }
        }
        if (cellType === 's') {
          const sIdx = Number(rawVal);
          val = Number.isInteger(sIdx) && sIdx >= 0 && sIdx < sharedStrings.length ? sharedStrings[sIdx] : rawVal;
        } else if (cellType === 'b') {
          val = rawVal === '1' || rawVal.toLowerCase() === 'true' ? 'TRUE' : 'FALSE';
        } else {
          val = rawVal;
          const styleAttr = c.getAttribute('s');
          if ((cellType === '' || cellType === 'n') && styleAttr !== null && rawVal.trim() !== '') {
            const styleIdx = Number(styleAttr);
            const dateKind =
              Number.isInteger(styleIdx) && styleIdx >= 0 && styleIdx < styleDateKinds.length
                ? styleDateKinds[styleIdx]
                : null;
            if (dateKind) {
              const formatted = formatExcelSerial(Number(rawVal), dateKind, date1904);
              if (formatted !== null) val = formatted;
            }
          }
        }
      }
      while (rowVals.length <= colIndex) rowVals.push('');
      rowVals[colIndex] = val;
    }
    // Trim trailing empty cells
    while (rowVals.length > 0 && rowVals[rowVals.length - 1] === '') {
      rowVals.pop();
    }
    if (rowVals.length > maxCols) maxCols = rowVals.length;
    if (rowVals.length > 0) {
      rows.push(rowVals);
    }
  }

  // Pad rectangular grid cleanly
  for (const row of rows) {
    while (row.length < maxCols) row.push('');
  }

  return { sheetNames, activeSheet, rows };
}
