/**
 * Cross-platform Windows Registry `.reg` parser, serializer, comparator & editor
 * for Web & HarmonyOS PC (100% camelCase DTO parity with native `cleardiff-core::registry`).
 */

import { readRawBytesWeb, writeRawBytesWeb } from './encodingBinary';

export type RegValueType =
  | 'string'
  | 'expandString'
  | 'dword'
  | 'qword'
  | 'multiString'
  | 'binary'
  | 'none'
  | 'deleteMarker';

export interface RegValueEntry {
  name: string;
  valueType: RegValueType;
  dataDisplay: string;
  rawHex: string;
}

export interface RegKeyNode {
  keyPath: string;
  deleted: boolean;
  values: Record<string, RegValueEntry>;
}

export interface RegDocument {
  header: string;
  keys: Record<string, RegKeyNode>;
}

export type RegDiffStatus = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface RegValueDiffRow {
  keyPath: string;
  valueName: string;
  status: RegDiffStatus;
  left: RegValueEntry | null;
  right: RegValueEntry | null;
}

export interface RegCompareResult {
  leftSource: string;
  rightSource: string;
  leftIsLive: boolean;
  rightIsLive: boolean;
  totalKeys: number;
  diffKeys: number;
  equalValues: number;
  modifiedValues: number;
  leftOnlyValues: number;
  rightOnlyValues: number;
  rows: RegValueDiffRow[];
  keyPaths: string[];
}

export interface RegEditOp {
  keyPath: string;
  valueName?: string | null;
  valueType?: RegValueType | null;
  dataDisplay?: string | null;
  deleteValue?: boolean;
  deleteKey?: boolean;
}

export interface ApplyRegEditsWebResult {
  content: string;
  bytesUtf16Le: Uint8Array;
  appliedCount: number;
  document: RegDocument;
}

const DEFAULT_REG_HEADER = 'Windows Registry Editor Version 5.00';

export function isRegFilePathWeb(path: string): boolean {
  const clean = path.trim();
  return Boolean(clean) && /\.reg$/i.test(clean);
}

export function isLiveRegistryPathWeb(source: string): boolean {
  const trimmed = source.trim();
  if (!trimmed) return false;
  const upper = trimmed.toUpperCase();
  if (upper.startsWith('REG://')) return true;
  return /^(?:HKCU|HKLM|HKCR|HKU|HKCC|HKEY_CURRENT_USER|HKEY_LOCAL_MACHINE|HKEY_CLASSES_ROOT|HKEY_USERS|HKEY_CURRENT_CONFIG)(?:\\|$)/.test(
    upper,
  );
}

function bytesToCommaHex(bytes: Uint8Array): string {
  if (bytes.length === 0) return '';
  const parts: string[] = new Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) {
    parts[i] = bytes[i].toString(16).padStart(2, '0');
  }
  return parts.join(',');
}

function bytesToUpperSpaceHex(bytes: Uint8Array): string {
  if (bytes.length === 0) return '';
  const parts: string[] = new Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) {
    parts[i] = bytes[i].toString(16).toUpperCase().padStart(2, '0');
  }
  return parts.join(' ');
}

function parseHexByteList(raw: string): Uint8Array {
  const tokens = raw
    .trim()
    .split(/[\s,]+/)
    .map((t) => t.trim())
    .filter((t) => t.length > 0);
  const out = new Uint8Array(tokens.length);
  let len = 0;
  for (let i = 0; i < tokens.length; i++) {
    const clean = tokens[i].replace(/^0x/i, '');
    if (/^[0-9a-fA-F]{1,2}$/.test(clean)) {
      out[len++] = Number.parseInt(clean, 16) & 0xff;
    }
  }
  return len === out.length ? out : out.subarray(0, len);
}

function encodeUtf16LeNullTerm(text: string): Uint8Array {
  const out = new Uint8Array((text.length + 1) * 2);
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    out[i * 2] = code & 0xff;
    out[i * 2 + 1] = (code >> 8) & 0xff;
  }
  out[text.length * 2] = 0;
  out[text.length * 2 + 1] = 0;
  return out;
}

function encodeUtf16LeMultiString(lines: string[]): Uint8Array {
  const clean = lines.filter((s, idx) => !(idx === lines.length - 1 && s === '' && lines.length === 1));
  if (clean.length === 0) {
    return new Uint8Array([0, 0, 0, 0]);
  }
  let totalUnits = 1; // final terminating NUL
  for (const s of clean) totalUnits += s.length + 1;
  const out = new Uint8Array(totalUnits * 2);
  let pos = 0;
  for (const s of clean) {
    for (let i = 0; i < s.length; i++) {
      const code = s.charCodeAt(i);
      out[pos++] = code & 0xff;
      out[pos++] = (code >> 8) & 0xff;
    }
    out[pos++] = 0;
    out[pos++] = 0;
  }
  out[pos++] = 0;
  out[pos++] = 0;
  return out;
}

function decodeRegUtf16LeString(bytes: Uint8Array, isRegedit4: boolean): string {
  if (bytes.length === 0) return '';
  if (isRegedit4) {
    let end = bytes.length;
    while (end > 0 && bytes[end - 1] === 0) end--;
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes.subarray(0, end));
  }
  const evenLen = bytes.length & ~1;
  let decoded = '';
  for (let i = 0; i < evenLen; i += 2) {
    const code = bytes[i] | (bytes[i + 1] << 8);
    if (code === 0) break;
    decoded += String.fromCharCode(code);
  }
  return decoded;
}

function decodeRegMultiString(bytes: Uint8Array, isRegedit4: boolean): string {
  if (bytes.length === 0) return '';
  const items: string[] = [];
  if (isRegedit4) {
    let cur = '';
    for (let i = 0; i < bytes.length; i++) {
      if (bytes[i] === 0) {
        if (cur.length === 0 && i + 1 >= bytes.length) break;
        items.push(cur);
        cur = '';
      } else {
        cur += String.fromCharCode(bytes[i]);
      }
    }
    if (cur.length > 0) items.push(cur);
  } else {
    const evenLen = bytes.length & ~1;
    let cur = '';
    for (let i = 0; i < evenLen; i += 2) {
      const code = bytes[i] | (bytes[i + 1] << 8);
      if (code === 0) {
        items.push(cur);
        cur = '';
      } else {
        cur += String.fromCharCode(code);
      }
    }
    if (cur.length > 0) items.push(cur);
  }
  while (items.length > 0 && items[items.length - 1] === '') {
    items.pop();
  }
  return items.join('\n');
}

function unescapeRegString(raw: string): string {
  let out = '';
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (ch === '\\' && i + 1 < raw.length) {
      const next = raw[++i];
      if (next === '"') out += '"';
      else if (next === '\\') out += '\\';
      else if (next === 'n') out += '\n';
      else if (next === 'r') out += '\r';
      else if (next === 't') out += '\t';
      else out += `\\${next}`;
    } else {
      out += ch;
    }
  }
  return out;
}

function escapeRegString(val: string): string {
  return val.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
}

function formatDwordEntry(name: string, n: number): RegValueEntry {
  const u32 = n >>> 0;
  const rawHex = u32.toString(16).padStart(8, '0');
  return {
    name,
    valueType: 'dword',
    dataDisplay: `0x${rawHex} (${u32})`,
    rawHex,
  };
}

function formatQwordEntryFromBytes(name: string, bytes: Uint8Array): RegValueEntry {
  const padded = new Uint8Array(8);
  padded.set(bytes.subarray(0, Math.min(8, bytes.length)), 0);
  let val = 0n;
  for (let i = 7; i >= 0; i--) {
    val = (val << 8n) | BigInt(padded[i]);
  }
  const hex64 = val.toString(16).padStart(16, '0');
  return {
    name,
    valueType: 'qword',
    dataDisplay: `0x${hex64} (${val.toString(10)})`,
    rawHex: bytesToCommaHex(padded),
  };
}

function parseDwordNumber(raw: string): number {
  const trimmed = raw.trim();
  const hexMatch = /^0x([0-9a-fA-F]+)/i.exec(trimmed);
  if (hexMatch) return Number.parseInt(hexMatch[1], 16) >>> 0;
  if (/^\d+$/.test(trimmed)) return Number.parseInt(trimmed, 10) >>> 0;
  if (/^[0-9a-fA-F]{1,8}$/.test(trimmed)) return Number.parseInt(trimmed, 16) >>> 0;
  const fallback = Number.parseInt(trimmed, 10);
  return Number.isFinite(fallback) ? fallback >>> 0 : 0;
}

function parseQwordBytes(raw: string): Uint8Array {
  const trimmed = raw.trim();
  if (/^[0-9a-fA-F]{1,2}(?:[\s,]+[0-9a-fA-F]{1,2}){1,7}$/.test(trimmed)) {
    const parsed = parseHexByteList(trimmed);
    const out = new Uint8Array(8);
    out.set(parsed.subarray(0, Math.min(8, parsed.length)), 0);
    return out;
  }
  let val = 0n;
  try {
    const hexMatch = /^0x([0-9a-fA-F]+)/i.exec(trimmed);
    if (hexMatch) {
      val = BigInt(`0x${hexMatch[1]}`);
    } else if (/^\d+$/.test(trimmed)) {
      val = BigInt(trimmed);
    } else {
      const parenDec = /\((\d+)\)/.exec(trimmed);
      if (parenDec) val = BigInt(parenDec[1]);
    }
  } catch {
    val = 0n;
  }
  const mask = (1n << 64n) - 1n;
  val = val & mask;
  const out = new Uint8Array(8);
  for (let i = 0; i < 8; i++) {
    out[i] = Number((val >> BigInt(i * 8)) & 0xffn);
  }
  return out;
}

function buildEntryFromEdit(
  name: string,
  valueType: RegValueType,
  dataDisplay: string,
): RegValueEntry {
  if (valueType === 'deleteMarker') {
    return { name, valueType: 'deleteMarker', dataDisplay: '-', rawHex: '' };
  }
  if (valueType === 'string') {
    return { name, valueType: 'string', dataDisplay, rawHex: '' };
  }
  if (valueType === 'expandString') {
    const bytes = encodeUtf16LeNullTerm(dataDisplay);
    return { name, valueType: 'expandString', dataDisplay, rawHex: bytesToCommaHex(bytes) };
  }
  if (valueType === 'multiString') {
    const lines = dataDisplay === '' ? [] : dataDisplay.replace(/\r\n/g, '\n').split('\n');
    const bytes = encodeUtf16LeMultiString(lines);
    return { name, valueType: 'multiString', dataDisplay: lines.join('\n'), rawHex: bytesToCommaHex(bytes) };
  }
  if (valueType === 'dword') {
    return formatDwordEntry(name, parseDwordNumber(dataDisplay));
  }
  if (valueType === 'qword') {
    return formatQwordEntryFromBytes(name, parseQwordBytes(dataDisplay));
  }
  if (valueType === 'none') {
    const bytes = parseHexByteList(dataDisplay);
    return { name, valueType: 'none', dataDisplay: bytesToUpperSpaceHex(bytes), rawHex: bytesToCommaHex(bytes) };
  }
  const bytes = parseHexByteList(dataDisplay);
  return { name, valueType: 'binary', dataDisplay: bytesToUpperSpaceHex(bytes), rawHex: bytesToCommaHex(bytes) };
}

function decodeRegBytesToText(bytes: Uint8Array): string {
  if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xfe) {
    return new TextDecoder('utf-16le', { fatal: false }).decode(bytes.subarray(2));
  }
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    return new TextDecoder('utf-16be', { fatal: false }).decode(bytes.subarray(2));
  }
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes.subarray(3));
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    try {
      return new TextDecoder('windows-1252', { fatal: false }).decode(bytes);
    } catch {
      return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
    }
  }
}

function parseValueAssignment(line: string): { name: string; rhs: string } | null {
  const trimmed = line.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith('@=')) {
    return { name: '@', rhs: trimmed.slice(2).trim() };
  }
  if (trimmed.startsWith('"')) {
    let i = 1;
    while (i < trimmed.length) {
      const ch = trimmed[i];
      if (ch === '\\' && i + 1 < trimmed.length) {
        i += 2;
        continue;
      }
      if (ch === '"') break;
      i++;
    }
    if (i >= trimmed.length) return null;
    const rawName = trimmed.slice(1, i);
    const rest = trimmed.slice(i + 1).trimStart();
    if (!rest.startsWith('=')) return null;
    const name = unescapeRegString(rawName);
    return { name: name === '' ? '@' : name, rhs: rest.slice(1).trim() };
  }
  return null;
}

function parseValueRhs(name: string, rhs: string, isRegedit4: boolean): RegValueEntry {
  if (rhs === '-') {
    return { name, valueType: 'deleteMarker', dataDisplay: '-', rawHex: '' };
  }
  if (rhs.startsWith('"')) {
    let end = rhs.length - 1;
    while (end > 0 && rhs[end] !== '"') end--;
    const inner = end > 0 ? rhs.slice(1, end) : rhs.slice(1);
    return {
      name,
      valueType: 'string',
      dataDisplay: unescapeRegString(inner),
      rawHex: '',
    };
  }
  const dwordMatch = /^dword:([0-9a-fA-F]{1,8})$/i.exec(rhs);
  if (dwordMatch) {
    return formatDwordEntry(name, Number.parseInt(dwordMatch[1], 16) >>> 0);
  }
  const hexTyped = /^hex(?:\(([0-9a-fA-F]+)\))?:(.*)$/i.exec(rhs);
  if (hexTyped) {
    const typeCode = hexTyped[1] ? Number.parseInt(hexTyped[1], 16) : 3;
    const bytes = parseHexByteList(hexTyped[2] ?? '');
    const rawHex = bytesToCommaHex(bytes);
    if (typeCode === 0) {
      return { name, valueType: 'none', dataDisplay: bytesToUpperSpaceHex(bytes), rawHex };
    }
    if (typeCode === 1) {
      return { name, valueType: 'string', dataDisplay: decodeRegUtf16LeString(bytes, isRegedit4), rawHex };
    }
    if (typeCode === 2) {
      return { name, valueType: 'expandString', dataDisplay: decodeRegUtf16LeString(bytes, isRegedit4), rawHex };
    }
    if (typeCode === 4) {
      const n =
        (bytes[0] ?? 0) |
        ((bytes[1] ?? 0) << 8) |
        ((bytes[2] ?? 0) << 16) |
        ((bytes[3] ?? 0) << 24);
      return formatDwordEntry(name, n >>> 0);
    }
    if (typeCode === 7) {
      return { name, valueType: 'multiString', dataDisplay: decodeRegMultiString(bytes, isRegedit4), rawHex };
    }
    if (typeCode === 0xb) {
      return formatQwordEntryFromBytes(name, bytes);
    }
    return { name, valueType: 'binary', dataDisplay: bytesToUpperSpaceHex(bytes), rawHex };
  }
  return { name, valueType: 'string', dataDisplay: rhs, rawHex: '' };
}

/**
 * Joins backslash-continued hex value lines in `.reg` files cleanly without corrupting
 * quoted string values that end with escaped backslashes.
 */
function joinRegContinuations(rawLines: string[]): string[] {
  const logical: string[] = [];
  let i = 0;
  while (i < rawLines.length) {
    let line = rawLines[i].replace(/\r$/, '');
    i++;
    const trimmed = line.trim();
    const isHexValueStart =
      (trimmed.startsWith('"') || trimmed.startsWith('@=')) && /=\s*hex(?:\([0-9a-fA-F]+\))?:/i.test(trimmed);
    if (isHexValueStart) {
      while (line.trimEnd().endsWith('\\') && i < rawLines.length) {
        line = line.trimEnd().slice(0, -1) + rawLines[i].replace(/\r$/, '').trimStart();
        i++;
      }
    }
    logical.push(line);
  }
  return logical;
}

/** Parses `.reg` text (UTF-8 or already decoded UTF-16LE) into a structured `RegDocument`. */
export function parseRegTextWeb(text: string): RegDocument {
  const stripped = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
  const lines = joinRegContinuations(stripped.split('\n'));
  let header = DEFAULT_REG_HEADER;
  let isRegedit4 = false;
  const keys: Record<string, RegKeyNode> = {};
  const keyLookup = new Map<string, string>();
  let currentKey: RegKeyNode | null = null;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith(';')) continue;
    if (/^Windows Registry Editor Version\s+/i.test(trimmed)) {
      header = trimmed;
      isRegedit4 = false;
      continue;
    }
    if (/^REGEDIT4$/i.test(trimmed)) {
      header = 'REGEDIT4';
      isRegedit4 = true;
      continue;
    }
    if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
      let body = trimmed.slice(1, -1).trim();
      let deleted = false;
      if (body.startsWith('-')) {
        deleted = true;
        body = body.slice(1).trim();
      }
      if (!body) continue;
      const lower = body.toLowerCase();
      const canonicalPath = keyLookup.get(lower) ?? body;
      if (!keyLookup.has(lower)) {
        keyLookup.set(lower, canonicalPath);
      }
      if (!keys[canonicalPath] || deleted) {
        keys[canonicalPath] = {
          keyPath: canonicalPath,
          deleted,
          values: deleted ? {} : (keys[canonicalPath]?.values ?? {}),
        };
      } else {
        keys[canonicalPath].deleted = false;
      }
      currentKey = keys[canonicalPath];
      continue;
    }
    if (!currentKey) continue;
    const assigned = parseValueAssignment(trimmed);
    if (!assigned) continue;
    const entry = parseValueRhs(assigned.name, assigned.rhs, isRegedit4);
    // Match value names case-insensitively inside the same key
    const targetLower = entry.name.toLowerCase();
    let existingKey: string | null = null;
    for (const k of Object.keys(currentKey.values)) {
      if (k.toLowerCase() === targetLower) {
        existingKey = k;
        break;
      }
    }
    if (existingKey && existingKey !== entry.name) {
      delete currentKey.values[existingKey];
    }
    currentKey.values[entry.name] = entry;
  }

  return { header, keys };
}

/** Decodes raw `.reg` bytes (UTF-16LE BOM, UTF-16BE BOM, UTF-8 BOM, UTF-8, or ANSI) into `RegDocument`. */
export function parseRegBytesWeb(bytes: Uint8Array): RegDocument {
  return parseRegTextWeb(decodeRegBytesToText(bytes));
}

function wrapHexLine(prefix: string, commaHex: string): string {
  if (!commaHex) return prefix;
  const full = `${prefix}${commaHex}`;
  if (full.length <= 78) return full;
  const pairs = commaHex.split(',');
  const outLines: string[] = [];
  let cur = prefix;
  for (let i = 0; i < pairs.length; i++) {
    const tok = i === pairs.length - 1 ? pairs[i] : `${pairs[i]},`;
    if (cur.length + tok.length > 77 && cur !== prefix && cur !== '  ') {
      outLines.push(`${cur}\\`);
      cur = `  ${tok}`;
    } else {
      cur += tok;
    }
  }
  outLines.push(cur);
  return outLines.join('\r\n');
}

function serializeRegValue(entry: RegValueEntry): string {
  const lhs = entry.name === '@' || entry.name === '' ? '@' : `"${escapeRegString(entry.name)}"`;
  if (entry.valueType === 'deleteMarker') {
    return `${lhs}=-`;
  }
  if (entry.valueType === 'string') {
    return `${lhs}="${escapeRegString(entry.dataDisplay)}"`;
  }
  if (entry.valueType === 'dword') {
    const rawHex = /^[0-9a-fA-F]{8}$/.test(entry.rawHex)
      ? entry.rawHex.toLowerCase()
      : parseDwordNumber(entry.dataDisplay).toString(16).padStart(8, '0');
    return `${lhs}=dword:${rawHex}`;
  }
  if (entry.valueType === 'qword') {
    const hex = entry.rawHex || bytesToCommaHex(parseQwordBytes(entry.dataDisplay));
    return wrapHexLine(`${lhs}=hex(b):`, hex);
  }
  if (entry.valueType === 'expandString') {
    const hex = entry.rawHex || bytesToCommaHex(encodeUtf16LeNullTerm(entry.dataDisplay));
    return wrapHexLine(`${lhs}=hex(2):`, hex);
  }
  if (entry.valueType === 'multiString') {
    const lines = entry.dataDisplay === '' ? [] : entry.dataDisplay.split('\n');
    const hex = entry.rawHex || bytesToCommaHex(encodeUtf16LeMultiString(lines));
    return wrapHexLine(`${lhs}=hex(7):`, hex);
  }
  if (entry.valueType === 'none') {
    const hex = entry.rawHex || bytesToCommaHex(parseHexByteList(entry.dataDisplay));
    return wrapHexLine(`${lhs}=hex(0):`, hex);
  }
  const hex = entry.rawHex || bytesToCommaHex(parseHexByteList(entry.dataDisplay));
  return wrapHexLine(`${lhs}=hex:`, hex);
}

/** Serializes a `RegDocument` to standard CRLF `.reg` text. */
export function serializeRegTextWeb(doc: RegDocument): string {
  const header = doc.header?.trim() || DEFAULT_REG_HEADER;
  const chunks: string[] = [header, ''];
  const sortedKeys = Object.values(doc.keys).sort((a, b) =>
    a.keyPath.toLowerCase().localeCompare(b.keyPath.toLowerCase()),
  );
  for (const node of sortedKeys) {
    if (node.deleted) {
      chunks.push(`[-${node.keyPath}]`);
      chunks.push('');
      continue;
    }
    chunks.push(`[${node.keyPath}]`);
    const vals = Object.values(node.values).sort((a, b) => {
      if (a.name === '@' && b.name !== '@') return -1;
      if (b.name === '@' && a.name !== '@') return 1;
      return a.name.toLowerCase().localeCompare(b.name.toLowerCase());
    });
    for (const val of vals) {
      chunks.push(serializeRegValue(val));
    }
    chunks.push('');
  }
  return `${chunks.join('\r\n')}\r\n`;
}

/** Serializes a `RegDocument` to Windows-standard UTF-16LE with `0xFF 0xFE` BOM. */
export function serializeRegUtf16LeWeb(doc: RegDocument): Uint8Array {
  const text = serializeRegTextWeb(doc);
  const out = new Uint8Array(2 + text.length * 2);
  out[0] = 0xff;
  out[1] = 0xfe;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    out[2 + i * 2] = code & 0xff;
    out[2 + i * 2 + 1] = (code >> 8) & 0xff;
  }
  return out;
}

function regEntriesEqual(a: RegValueEntry, b: RegValueEntry): boolean {
  return (
    a.valueType === b.valueType &&
    a.dataDisplay === b.dataDisplay &&
    a.rawHex.toLowerCase() === b.rawHex.toLowerCase()
  );
}

function compareRegDocumentsWeb(
  leftDoc: RegDocument,
  rightDoc: RegDocument,
  leftSource: string,
  rightSource: string,
): RegCompareResult {
  const leftByLower = new Map<string, RegKeyNode>();
  const rightByLower = new Map<string, RegKeyNode>();
  const displayKeyByLower = new Map<string, string>();

  for (const node of Object.values(leftDoc.keys)) {
    const lk = node.keyPath.toLowerCase();
    leftByLower.set(lk, node);
    displayKeyByLower.set(lk, node.keyPath);
  }
  for (const node of Object.values(rightDoc.keys)) {
    const lk = node.keyPath.toLowerCase();
    rightByLower.set(lk, node);
    if (!displayKeyByLower.has(lk)) displayKeyByLower.set(lk, node.keyPath);
  }

  const allKeyLowers = Array.from(displayKeyByLower.keys()).sort();
  const keyPaths = allKeyLowers.map((lk) => displayKeyByLower.get(lk)!);

  const rows: RegValueDiffRow[] = [];
  let diffKeys = 0;
  let equalValues = 0;
  let modifiedValues = 0;
  let leftOnlyValues = 0;
  let rightOnlyValues = 0;

  for (const lk of allKeyLowers) {
    const keyPath = displayKeyByLower.get(lk)!;
    const lKey = leftByLower.get(lk) ?? null;
    const rKey = rightByLower.get(lk) ?? null;
    let keyHasDiff = false;

    const lVals = new Map<string, RegValueEntry>();
    const rVals = new Map<string, RegValueEntry>();
    const valDisplay = new Map<string, string>();

    if (lKey && !lKey.deleted) {
      for (const v of Object.values(lKey.values)) {
        const vl = v.name.toLowerCase();
        lVals.set(vl, v);
        valDisplay.set(vl, v.name);
      }
    }
    if (rKey && !rKey.deleted) {
      for (const v of Object.values(rKey.values)) {
        const vl = v.name.toLowerCase();
        rVals.set(vl, v);
        if (!valDisplay.has(vl)) valDisplay.set(vl, v.name);
      }
    }

    const sortedValLowers = Array.from(valDisplay.keys()).sort((a, b) => {
      if (a === '@' && b !== '@') return -1;
      if (b === '@' && a !== '@') return 1;
      return a.localeCompare(b);
    });

    if (sortedValLowers.length === 0) {
      // Represent empty or key-deletion entries explicitly so key-level diffs are visible
      const lMarker: RegValueEntry | null = lKey
        ? {
            name: '',
            valueType: lKey.deleted ? 'deleteMarker' : 'none',
            dataDisplay: lKey.deleted ? '[-KEY]' : '(empty key)',
            rawHex: '',
          }
        : null;
      const rMarker: RegValueEntry | null = rKey
        ? {
            name: '',
            valueType: rKey.deleted ? 'deleteMarker' : 'none',
            dataDisplay: rKey.deleted ? '[-KEY]' : '(empty key)',
            rawHex: '',
          }
        : null;
      let status: RegDiffStatus;
      if (lMarker && rMarker) {
        status = regEntriesEqual(lMarker, rMarker) ? 'equal' : 'modified';
      } else if (lMarker) {
        status = 'leftOnly';
      } else {
        status = 'rightOnly';
      }
      if (status === 'equal') equalValues++;
      else {
        keyHasDiff = true;
        if (status === 'modified') modifiedValues++;
        else if (status === 'leftOnly') leftOnlyValues++;
        else rightOnlyValues++;
      }
      rows.push({ keyPath, valueName: '', status, left: lMarker, right: rMarker });
    } else {
      for (const vl of sortedValLowers) {
        const valueName = valDisplay.get(vl)!;
        const lv = lVals.get(vl) ?? null;
        const rv = rVals.get(vl) ?? null;
        let status: RegDiffStatus;
        if (lv && rv) {
          status = regEntriesEqual(lv, rv) ? 'equal' : 'modified';
        } else if (lv) {
          status = 'leftOnly';
        } else {
          status = 'rightOnly';
        }
        if (status === 'equal') equalValues++;
        else {
          keyHasDiff = true;
          if (status === 'modified') modifiedValues++;
          else if (status === 'leftOnly') leftOnlyValues++;
          else rightOnlyValues++;
        }
        rows.push({ keyPath, valueName, status, left: lv, right: rv });
      }
    }

    if (keyHasDiff) diffKeys++;
  }

  return {
    leftSource,
    rightSource,
    leftIsLive: isLiveRegistryPathWeb(leftSource),
    rightIsLive: isLiveRegistryPathWeb(rightSource),
    totalKeys: keyPaths.length,
    diffKeys,
    equalValues,
    modifiedValues,
    leftOnlyValues,
    rightOnlyValues,
    rows,
    keyPaths,
  };
}

/** Compares two `.reg` file texts and returns the exact camelCase `RegCompareResult` DTO. */
export function compareRegistryTextWeb(
  leftContent: string,
  rightContent: string,
  leftSource = 'left.reg',
  rightSource = 'right.reg',
): RegCompareResult {
  const leftDoc = parseRegTextWeb(leftContent);
  const rightDoc = parseRegTextWeb(rightContent);
  return compareRegDocumentsWeb(leftDoc, rightDoc, leftSource, rightSource);
}

/** Compares two `.reg` raw byte buffers (supports UTF-16LE BOM + UTF-8 + ANSI). */
export function compareRegistryBytesWeb(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  leftSource = 'left.reg',
  rightSource = 'right.reg',
): RegCompareResult {
  const leftDoc = parseRegBytesWeb(leftBytes);
  const rightDoc = parseRegBytesWeb(rightBytes);
  return compareRegDocumentsWeb(leftDoc, rightDoc, leftSource, rightSource);
}

/** Loads and compares two `.reg` files via WebEngine / HarmonyOS filesystem bridge. */
export async function compareRegistryFilesWeb(
  leftPath: string,
  rightPath: string,
): Promise<RegCompareResult> {
  if (isLiveRegistryPathWeb(leftPath) || isLiveRegistryPathWeb(rightPath)) {
    throw new Error(
      '当前离线环境不支持直接读取实时系统注册表，请导出 .reg 文件后对比 / Live system registry access is unavailable in this runtime; please export .reg files to compare',
    );
  }
  const [lb, rb] = await Promise.all([readRawBytesWeb(leftPath), readRawBytesWeb(rightPath)]);
  return compareRegistryBytesWeb(lb, rb, leftPath, rightPath);
}

/**
 * Applies structured registry edits (`RegEditOp[]`) to `.reg` content or `RegDocument`
 * and returns both updated text and UTF-16LE BOM bytes.
 */
export function applyRegEditsWeb(
  contentOrDoc: string | RegDocument,
  ops: RegEditOp[],
): ApplyRegEditsWebResult {
  const doc: RegDocument =
    typeof contentOrDoc === 'string'
      ? parseRegTextWeb(contentOrDoc)
      : {
          header: contentOrDoc.header || DEFAULT_REG_HEADER,
          keys: Object.fromEntries(
            Object.entries(contentOrDoc.keys).map(([k, node]) => [
              k,
              {
                keyPath: node.keyPath,
                deleted: node.deleted,
                values: { ...node.values },
              },
            ]),
          ),
        };

  const findKeyActual = (targetPath: string): string | null => {
    const lower = targetPath.toLowerCase();
    for (const k of Object.keys(doc.keys)) {
      if (k.toLowerCase() === lower) return k;
    }
    return null;
  };

  const findValActual = (node: RegKeyNode, targetVal: string): string | null => {
    const lower = targetVal.toLowerCase();
    for (const k of Object.keys(node.values)) {
      if (k.toLowerCase() === lower) return k;
    }
    return null;
  };

  let appliedCount = 0;

  for (const op of ops || []) {
    const keyPath = (op.keyPath ?? '').trim();
    if (!keyPath) continue;
    const existingKey = findKeyActual(keyPath);

    if (op.deleteKey) {
      if (existingKey) {
        delete doc.keys[existingKey];
        appliedCount++;
      } else if (op.valueType === 'deleteMarker') {
        doc.keys[keyPath] = { keyPath, deleted: true, values: {} };
        appliedCount++;
      }
      continue;
    }

    const rawName = op.valueName ?? '@';
    const normName = rawName === '' ? '@' : rawName;

    if (op.deleteValue) {
      if (existingKey) {
        const node = doc.keys[existingKey];
        const valKey = findValActual(node, normName);
        if (valKey) {
          delete node.values[valKey];
          appliedCount++;
        }
      }
      continue;
    }

    const targetKey = existingKey ?? keyPath;
    if (!doc.keys[targetKey]) {
      doc.keys[targetKey] = { keyPath: targetKey, deleted: false, values: {} };
    }
    const node = doc.keys[targetKey];
    node.deleted = false;
    const valueType: RegValueType = op.valueType ?? 'string';
    const dataDisplay = op.dataDisplay ?? '';
    const existingVal = findValActual(node, normName);
    if (existingVal && existingVal !== normName) {
      delete node.values[existingVal];
    }
    node.values[normName] = buildEntryFromEdit(normName, valueType, dataDisplay);
    appliedCount++;
  }

  return {
    content: serializeRegTextWeb(doc),
    bytesUtf16Le: serializeRegUtf16LeWeb(doc),
    appliedCount,
    document: doc,
  };
}

/** Loads a `.reg` file, applies edits, and writes UTF-16LE BOM `.reg` output back to disk/demo storage. */
export async function applyRegEditsToFileWeb(path: string, ops: RegEditOp[]): Promise<number> {
  if (isLiveRegistryPathWeb(path)) {
    throw new Error(
      '当前离线环境不支持直接写入实时系统注册表 / Live system registry writes are unavailable in this runtime',
    );
  }
  const origBytes = await readRawBytesWeb(path);
  const doc = parseRegBytesWeb(origBytes);
  const res = applyRegEditsWeb(doc, ops);
  await writeRawBytesWeb(path, res.bytesUtf16Le);
  return res.appliedCount;
}
