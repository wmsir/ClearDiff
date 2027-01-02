/**
 * Pure-TypeScript Cross-Format Structured Configuration Compare engine (JSON / YAML / TOML / INI).
 *
 * Parses each side independently into a canonical format-neutral tree, renders both sides into
 * key-sorted 2-space canonical JSON for side-by-side text diffing, and produces deterministic
 * path-level diff entries matching the desktop engine DTO shape.
 */

import type { TextDiffOptions, TextDiffResult } from '../types';
import { diffTextsWeb } from './textDiffAlgo';

const MAX_CONFIG_DEPTH = 64;

export type ConfigFormatWeb = 'json' | 'yaml' | 'toml' | 'ini';

export type CrossFormatChangeKindWeb =
  | 'equal'
  | 'added'
  | 'removed'
  | 'modified'
  | 'typeChanged';

export type ConfigValueWeb =
  | { kind: 'null' }
  | { kind: 'bool'; value: boolean }
  | { kind: 'number'; value: string }
  | { kind: 'string'; value: string }
  | { kind: 'array'; value: ConfigValueWeb[] }
  | { kind: 'object'; value: Map<string, ConfigValueWeb> };

export interface CrossFormatDiffEntryWeb {
  path: string;
  kind: CrossFormatChangeKindWeb;
  leftValue: string | null;
  rightValue: string | null;
  leftType: string | null;
  rightType: string | null;
}

export interface CrossFormatCompareResultWeb {
  leftFormat: string;
  rightFormat: string;
  canonicalLeft: string;
  canonicalRight: string;
  equalCount: number;
  addedCount: number;
  removedCount: number;
  modifiedCount: number;
  typeChangedCount: number;
  entries: CrossFormatDiffEntryWeb[];
  textDiff: TextDiffResult;
}

function configTypeName(val: ConfigValueWeb): string {
  switch (val.kind) {
    case 'null':
      return 'null';
    case 'bool':
      return 'boolean';
    case 'number':
      return 'number';
    case 'string':
      return 'string';
    case 'array':
      return 'array';
    case 'object':
      return 'object';
  }
}

function configValuesEqual(a: ConfigValueWeb, b: ConfigValueWeb): boolean {
  if (a.kind !== b.kind) return false;
  switch (a.kind) {
    case 'null':
      return true;
    case 'bool':
      return a.value === (b as { kind: 'bool'; value: boolean }).value;
    case 'number':
      return a.value === (b as { kind: 'number'; value: string }).value;
    case 'string':
      return a.value === (b as { kind: 'string'; value: string }).value;
    case 'array': {
      const ba = (b as { kind: 'array'; value: ConfigValueWeb[] }).value;
      if (a.value.length !== ba.length) return false;
      for (let i = 0; i < a.value.length; i++) {
        if (!configValuesEqual(a.value[i], ba[i])) return false;
      }
      return true;
    }
    case 'object': {
      const bm = (b as { kind: 'object'; value: Map<string, ConfigValueWeb> }).value;
      if (a.value.size !== bm.size) return false;
      for (const [k, v] of a.value.entries()) {
        const bv = bm.get(k);
        if (!bv || !configValuesEqual(v, bv)) return false;
      }
      return true;
    }
  }
}

function renderCompactJson(value: ConfigValueWeb): string {
  switch (value.kind) {
    case 'null':
      return 'null';
    case 'bool':
      return value.value ? 'true' : 'false';
    case 'number':
      return value.value;
    case 'string':
      return JSON.stringify(value.value);
    case 'array':
      return `[${value.value.map(renderCompactJson).join(',')}]`;
    case 'object': {
      const keys = Array.from(value.value.keys()).sort();
      return `{${keys.map((k) => `${JSON.stringify(k)}:${renderCompactJson(value.value.get(k)!)}`).join(',')}}`;
    }
  }
}

function renderPrettyJson(value: ConfigValueWeb, depth: number): string {
  const indent = '  '.repeat(depth);
  const childIndent = '  '.repeat(depth + 1);
  switch (value.kind) {
    case 'null':
      return 'null';
    case 'bool':
      return value.value ? 'true' : 'false';
    case 'number':
      return value.value;
    case 'string':
      return JSON.stringify(value.value);
    case 'array': {
      if (value.value.length === 0) return '[]';
      const parts = value.value.map((item) => `${childIndent}${renderPrettyJson(item, depth + 1)}`);
      return `[\n${parts.join(',\n')}\n${indent}]`;
    }
    case 'object': {
      if (value.value.size === 0) return '{}';
      const keys = Array.from(value.value.keys()).sort();
      const parts = keys.map(
        (k) => `${childIndent}${JSON.stringify(k)}: ${renderPrettyJson(value.value.get(k)!, depth + 1)}`,
      );
      return `{\n${parts.join(',\n')}\n${indent}}`;
    }
  }
}

/**
 * Renders a `ConfigValueWeb` into deterministic 2-space indented canonical JSON with
 * recursively sorted object keys.
 */
export function renderCanonicalJsonWeb(value: ConfigValueWeb): string {
  return renderPrettyJson(value, 0);
}

// ============================================================================
// Format Normalization & Auto-Detection
// ============================================================================

function normalizeExplicitFormat(raw: string): ConfigFormatWeb {
  switch (raw) {
    case 'json':
    case 'jsonc':
      return 'json';
    case 'yaml':
    case 'yml':
      return 'yaml';
    case 'toml':
      return 'toml';
    case 'ini':
    case 'conf':
    case 'cfg':
    case 'properties':
    case 'env':
      return 'ini';
    default:
      throw new Error(`Unsupported config format: ${raw}`);
  }
}

function detectFormatFromHint(hint: string): ConfigFormatWeb | null {
  const trimmed = hint.trim().replace(/^"+|"+$/g, '');
  const parts = trimmed.split(/[/\\]/);
  const fileName = parts[parts.length - 1] ?? trimmed;
  const dot = fileName.lastIndexOf('.');
  if (dot < 0) return null;
  const ext = fileName.slice(dot + 1).toLowerCase();
  switch (ext) {
    case 'json':
    case 'jsonc':
      return 'json';
    case 'yaml':
    case 'yml':
      return 'yaml';
    case 'toml':
      return 'toml';
    case 'ini':
    case 'conf':
    case 'cfg':
    case 'properties':
    case 'env':
      return 'ini';
    default:
      return null;
  }
}

function tryParse(fn: () => ConfigValueWeb): boolean {
  try {
    fn();
    return true;
  } catch {
    return false;
  }
}

function sniffConfigFormat(text: string): ConfigFormatWeb {
  const sample = text.replace(/^\uFEFF/, '').trim();
  if (!sample) {
    throw new Error('Empty configuration content');
  }

  if (
    (sample.startsWith('{') ||
      sample.startsWith('[') ||
      sample.startsWith('//') ||
      sample.startsWith('/*')) &&
    tryParse(() => parseJsonConfig(sample))
  ) {
    return 'json';
  }

  const norm = sample.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  let semicolonComments = 0;
  let tomlArrayTables = 0;
  let sectionHeaders = 0;
  let eqLines = 0;
  let yamlDocMarker = false;
  let yamlSeq = 0;
  let yamlKv = 0;

  for (const rawLine of norm.split('\n')) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    if (trimmed.startsWith(';')) {
      semicolonComments++;
      continue;
    }
    if (trimmed.startsWith('#')) continue;
    if (trimmed === '---') {
      yamlDocMarker = true;
      continue;
    }
    if (trimmed.startsWith('[[') && trimmed.endsWith(']]') && !trimmed.includes('=')) {
      tomlArrayTables++;
      continue;
    }
    if (trimmed.startsWith('[') && trimmed.endsWith(']') && !trimmed.includes('=')) {
      sectionHeaders++;
      continue;
    }
    if (trimmed === '-' || trimmed.startsWith('- ')) {
      yamlSeq++;
      continue;
    }
    const eqPos = findUnquotedChar(trimmed, '=', false);
    const colonPos = findYamlColonPos(trimmed, false);
    if (eqPos >= 0 && colonPos >= 0) {
      if (eqPos < colonPos) eqLines++;
      else yamlKv++;
    } else if (eqPos >= 0) {
      eqLines++;
    } else if (colonPos >= 0) {
      yamlKv++;
    }
  }

  if (
    (yamlDocMarker || yamlKv > 0 || yamlSeq > 0) &&
    eqLines === 0 &&
    sectionHeaders === 0 &&
    tomlArrayTables === 0 &&
    semicolonComments === 0 &&
    tryParse(() => parseYamlConfig(sample))
  ) {
    return 'yaml';
  }

  if (tomlArrayTables > 0 && tryParse(() => parseTomlConfig(sample))) {
    return 'toml';
  }

  if (semicolonComments > 0 && tryParse(() => parseIniConfig(sample))) {
    return 'ini';
  }

  if (sectionHeaders > 0 || eqLines > 0) {
    if (tryParse(() => parseTomlConfig(sample))) return 'toml';
    if (tryParse(() => parseIniConfig(sample))) return 'ini';
  }

  if ((yamlDocMarker || yamlKv > 0 || yamlSeq > 0) && tryParse(() => parseYamlConfig(sample))) {
    return 'yaml';
  }

  if (tryParse(() => parseJsonConfig(sample))) return 'json';
  if (tryParse(() => parseTomlConfig(sample))) return 'toml';
  if (tryParse(() => parseYamlConfig(sample))) return 'yaml';
  if (tryParse(() => parseIniConfig(sample))) return 'ini';

  throw new Error('Unable to detect configuration format (supported: json, yaml, toml, ini)');
}

/**
 * Detects the configuration format (`'json'`, `'yaml'`, `'toml'`, or `'ini'`) from an
 * explicit override, file path/name hint, or content sniffing.
 */
export function detectConfigFormatWeb(
  text: string,
  explicitFormat?: string | null,
  fileHint?: string | null,
): ConfigFormatWeb {
  if (explicitFormat) {
    const norm = explicitFormat.trim().toLowerCase();
    if (norm && norm !== 'auto') {
      return normalizeExplicitFormat(norm);
    }
  }
  if (fileHint) {
    const byHint = detectFormatFromHint(fileHint);
    if (byHint) return byHint;
  }
  return sniffConfigFormat(text);
}

/**
 * Parses a configuration string into a canonical `ConfigValueWeb` tree.
 */
export function parseConfigValueWeb(
  text: string,
  format?: string | null,
  fileHint?: string | null,
): { format: ConfigFormatWeb; value: ConfigValueWeb } {
  const resolved = detectConfigFormatWeb(text, format, fileHint);
  let value: ConfigValueWeb;
  if (resolved === 'json') value = parseJsonConfig(text);
  else if (resolved === 'yaml') value = parseYamlConfig(text);
  else if (resolved === 'toml') value = parseTomlConfig(text);
  else value = parseIniConfig(text);
  return { format: resolved, value };
}

// ============================================================================
// Shared String, Number, Flow & Path Helpers
// ============================================================================

function isAsciiDigitChar(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return c >= 48 && c <= 57;
}

function isAsciiHexChar(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (c >= 48 && c <= 57) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102);
}

function isAsciiWsChar(ch: string): boolean {
  return ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n';
}

function unescapeDoubleQuoted(inner: string): string {
  let out = '';
  for (let i = 0; i < inner.length; i++) {
    const ch = inner[i];
    if (ch !== '\\') {
      out += ch;
      continue;
    }
    i++;
    if (i >= inner.length) {
      throw new Error('Trailing backslash in double-quoted string');
    }
    const esc = inner[i];
    switch (esc) {
      case '"':
        out += '"';
        break;
      case '\\':
        out += '\\';
        break;
      case '/':
        out += '/';
        break;
      case 'b':
        out += '\b';
        break;
      case 'f':
        out += '\f';
        break;
      case 'n':
        out += '\n';
        break;
      case 'r':
        out += '\r';
        break;
      case 't':
        out += '\t';
        break;
      case '0':
        out += '\0';
        break;
      case 'u': {
        if (i + 4 >= inner.length) {
          throw new Error('Incomplete \\uXXXX escape sequence');
        }
        const hex = inner.slice(i + 1, i + 5);
        if (!/^[0-9a-fA-F]{4}$/.test(hex)) {
          throw new Error(`Invalid \\u escape: \\u${hex}`);
        }
        const code = Number.parseInt(hex, 16);
        i += 4;
        if (
          code >= 0xd800 &&
          code <= 0xdbff &&
          i + 6 < inner.length &&
          inner[i + 1] === '\\' &&
          inner[i + 2] === 'u'
        ) {
          const lowHex = inner.slice(i + 3, i + 7);
          if (!/^[0-9a-fA-F]{4}$/.test(lowHex)) {
            throw new Error(`Invalid UTF-16 surrogate escape: \\u${lowHex}`);
          }
          const low = Number.parseInt(lowHex, 16);
          if (low < 0xdc00 || low > 0xdfff) {
            throw new Error('Invalid UTF-16 low surrogate');
          }
          const cp = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
          out += String.fromCodePoint(cp);
          i += 6;
        } else {
          if (code >= 0xd800 && code <= 0xdfff) {
            throw new Error(`Invalid Unicode codepoint: \\u${hex}`);
          }
          out += String.fromCodePoint(code);
        }
        break;
      }
      case 'U': {
        if (i + 8 >= inner.length) {
          throw new Error('Incomplete \\UXXXXXXXX escape sequence');
        }
        const hex = inner.slice(i + 1, i + 9);
        if (!/^[0-9a-fA-F]{8}$/.test(hex)) {
          throw new Error(`Invalid \\U escape: \\U${hex}`);
        }
        const code = Number.parseInt(hex, 16);
        if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
          throw new Error(`Invalid Unicode codepoint: \\U${hex}`);
        }
        out += String.fromCodePoint(code);
        i += 8;
        break;
      }
      default:
        out += esc;
        break;
    }
  }
  return out;
}

function unquoteYamlOrIniString(raw: string): string | null {
  if (raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')) {
    return unescapeDoubleQuoted(raw.slice(1, -1));
  }
  if (raw.length >= 2 && raw.startsWith("'") && raw.endsWith("'")) {
    return raw.slice(1, -1).replace(/''/g, "'");
  }
  return null;
}

function hasValidUnderscores(s: string, radixHex: boolean): boolean {
  if (!s || s.startsWith('_') || s.endsWith('_') || s.includes('__')) return false;
  for (let i = 0; i < s.length; i++) {
    if (s[i] === '_') {
      const prev = s[i - 1];
      const next = s[i + 1];
      const ok = radixHex
        ? isAsciiHexChar(prev) && isAsciiHexChar(next)
        : isAsciiDigitChar(prev) && isAsciiDigitChar(next);
      if (!ok) return false;
    }
  }
  return true;
}

function parseCanonicalNumber(
  raw: string,
  allowUnderscores: boolean,
  allowPrefixedRadices: boolean,
): string | null {
  const s = raw.trim();
  if (!s) return null;

  let sign = '';
  let rest = s;
  if (s.startsWith('-')) {
    sign = '-';
    rest = s.slice(1);
  } else if (s.startsWith('+')) {
    rest = s.slice(1);
  }
  if (!rest) return null;

  if (allowPrefixedRadices && sign === '') {
    if (rest.startsWith('0x') || rest.startsWith('0X')) {
      const hex = rest.slice(2);
      if (!allowUnderscores && hex.includes('_')) return null;
      if (!hasValidUnderscores(hex, true)) return null;
      const clean = hex.replace(/_/g, '');
      if (!/^[0-9a-fA-F]+$/.test(clean)) return null;
      try {
        return BigInt(`0x${clean}`).toString(10);
      } catch {
        return null;
      }
    }
    if (rest.startsWith('0o') || rest.startsWith('0O')) {
      const oct = rest.slice(2);
      if (!allowUnderscores && oct.includes('_')) return null;
      if (!hasValidUnderscores(oct, false)) return null;
      const clean = oct.replace(/_/g, '');
      if (!/^[0-7]+$/.test(clean)) return null;
      try {
        return BigInt(`0o${clean}`).toString(10);
      } catch {
        return null;
      }
    }
    if (rest.startsWith('0b') || rest.startsWith('0B')) {
      const bin = rest.slice(2);
      if (!allowUnderscores && bin.includes('_')) return null;
      if (!hasValidUnderscores(bin, false)) return null;
      const clean = bin.replace(/_/g, '');
      if (!/^[01]+$/.test(clean)) return null;
      try {
        return BigInt(`0b${clean}`).toString(10);
      } catch {
        return null;
      }
    }
  }

  if (!allowUnderscores && rest.includes('_')) return null;

  const isFloat = rest.includes('.') || rest.includes('e') || rest.includes('E');
  if (!isFloat) {
    if (!hasValidUnderscores(rest, false)) return null;
    const clean = rest.replace(/_/g, '');
    if (!/^\d+$/.test(clean)) return null;
    if (clean.length > 1 && clean.startsWith('0')) return null;
    try {
      const val = BigInt(sign ? `-${clean}` : clean);
      return val.toString(10);
    } catch {
      return null;
    }
  }

  if (!hasValidUnderscores(rest, false)) return null;
  if (rest.startsWith('.') || rest.endsWith('.')) return null;
  const clean = rest.replace(/_/g, '');
  const intPart = clean.split(/[.eE]/)[0] ?? '';
  if (!intPart || !/^\d+$/.test(intPart) || (intPart.length > 1 && intPart.startsWith('0'))) {
    return null;
  }
  const dotIdx = clean.indexOf('.');
  if (dotIdx >= 0) {
    const afterDot = clean.slice(dotIdx + 1);
    const frac = afterDot.split(/[eE]/)[0] ?? '';
    if (!frac || !/^\d+$/.test(frac)) return null;
  }
  const full = sign ? `-${clean}` : clean;
  const num = Number(full);
  if (!Number.isFinite(num)) return null;
  if (Object.is(num, -0)) return '0';
  return JSON.stringify(num);
}

function findUnquotedChar(s: string, target: string, stopOnSemicolon: boolean): number {
  let quote: string | null = null;
  let escaped = false;
  let bracketDepth = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '[' || ch === '{') {
      bracketDepth++;
    } else if (ch === ']' || ch === '}') {
      if (bracketDepth > 0) bracketDepth--;
    } else if (ch === '#') {
      break;
    } else if (stopOnSemicolon && ch === ';') {
      break;
    } else if (ch === target && bracketDepth === 0) {
      return i;
    }
  }
  return -1;
}

function splitFlowItems(inner: string): string[] {
  const parts: string[] = [];
  let start = 0;
  let quote: string | null = null;
  let escaped = false;
  let depth = 0;

  for (let i = 0; i < inner.length; i++) {
    const ch = inner[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '[' || ch === '{') {
      depth++;
    } else if (ch === ']' || ch === '}') {
      depth--;
      if (depth < 0) throw new Error('Unmatched closing bracket in inline collection');
    } else if (ch === ',' && depth === 0) {
      const piece = inner.slice(start, i).trim();
      if (piece) parts.push(piece);
      start = i + 1;
    }
  }
  if (quote !== null || depth !== 0) {
    throw new Error('Unclosed quote or bracket in inline collection');
  }
  const tail = inner.slice(start).trim();
  if (tail) parts.push(tail);
  return parts;
}

function bracketBalance(s: string, hashCommentRequiresWs: boolean): number {
  let quote: string | null = null;
  let escaped = false;
  let depth = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '#' && (!hashCommentRequiresWs || i === 0 || isAsciiWsChar(s[i - 1]))) {
      break;
    } else if (ch === '[' || ch === '{') {
      depth++;
    } else if (ch === ']' || ch === '}') {
      depth--;
    }
  }
  return depth;
}

// ============================================================================
// 1. JSON / JSONC Parser
// ============================================================================

function stripJsoncCommentsAndTrailingCommas(input: string): string {
  const len = input.length;
  let noComments = '';
  let i = 0;
  let inString = false;
  let escaped = false;

  while (i < len) {
    const ch = input[i];
    if (inString) {
      noComments += ch;
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      i++;
      continue;
    }
    if (ch === '"') {
      inString = true;
      noComments += ch;
      i++;
      continue;
    }
    if (ch === '/' && i + 1 < len && input[i + 1] === '/') {
      i += 2;
      while (i < len && input[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && i + 1 < len && input[i + 1] === '*') {
      i += 2;
      while (i + 1 < len && !(input[i] === '*' && input[i + 1] === '/')) i++;
      i = Math.min(len, i + 2);
      continue;
    }
    noComments += ch;
    i++;
  }

  let out = '';
  const nlen = noComments.length;
  inString = false;
  escaped = false;
  for (let j = 0; j < nlen; j++) {
    const ch = noComments[j];
    if (inString) {
      out += ch;
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === ',') {
      let k = j + 1;
      while (k < nlen && isAsciiWsChar(noComments[k])) k++;
      if (k < nlen && (noComments[k] === '}' || noComments[k] === ']')) {
        continue;
      }
    }
    out += ch;
  }
  return out;
}

function jsToConfigValue(val: unknown, depth: number): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`Configuration nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  if (val === null || val === undefined) return { kind: 'null' };
  if (typeof val === 'boolean') return { kind: 'bool', value: val };
  if (typeof val === 'number') {
    return { kind: 'number', value: Object.is(val, -0) ? '0' : JSON.stringify(val) };
  }
  if (typeof val === 'string') return { kind: 'string', value: val };
  if (Array.isArray(val)) {
    return { kind: 'array', value: val.map((item) => jsToConfigValue(item, depth + 1)) };
  }
  if (typeof val === 'object') {
    const map = new Map<string, ConfigValueWeb>();
    const rec = val as Record<string, unknown>;
    for (const key of Object.keys(rec).sort()) {
      map.set(key, jsToConfigValue(rec[key], depth + 1));
    }
    return { kind: 'object', value: map };
  }
  return { kind: 'string', value: String(val) };
}

function parseJsonConfig(text: string): ConfigValueWeb {
  const cleaned = text.replace(/^\uFEFF/, '').trim();
  if (!cleaned) throw new Error('Empty JSON document');
  let parsed: unknown;
  try {
    parsed = JSON.parse(cleaned);
  } catch (strictErr) {
    const stripped = stripJsoncCommentsAndTrailingCommas(cleaned);
    try {
      parsed = JSON.parse(stripped);
    } catch {
      throw new Error(
        `Invalid JSON: ${strictErr instanceof Error ? strictErr.message : String(strictErr)}`,
      );
    }
  }
  return jsToConfigValue(parsed, 0);
}

// ============================================================================
// 2. YAML Parser
// ============================================================================

function findYamlColonPos(s: string, allowTightAfterQuote: boolean): number {
  let quote: string | null = null;
  let escaped = false;
  let bracketDepth = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '[' || ch === '{') {
      bracketDepth++;
    } else if (ch === ']' || ch === '}') {
      if (bracketDepth > 0) bracketDepth--;
    } else if (ch === '#' && (i === 0 || isAsciiWsChar(s[i - 1]))) {
      break;
    } else if (ch === ':' && bracketDepth === 0) {
      const atEnd = i + 1 >= s.length;
      const nextWs = !atEnd && isAsciiWsChar(s[i + 1]);
      const prevQuote = allowTightAfterQuote && i > 0 && (s[i - 1] === '"' || s[i - 1] === "'");
      if (atEnd || nextWs || prevQuote) return i;
    }
  }
  return -1;
}

function stripYamlInlineComment(s: string): string {
  let quote: string | null = null;
  let escaped = false;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '#' && (i === 0 || isAsciiWsChar(s[i - 1]))) {
      return s.slice(0, i).trimEnd();
    }
  }
  if (quote !== null) throw new Error('Unclosed quoted string in YAML');
  return s.trimEnd();
}

function isYamlBlockScalarHeader(s: string): boolean {
  return s === '|' || s === '|-' || s === '|+' || s === '>' || s === '>-' || s === '>+';
}

function parseYamlScalar(raw: string): ConfigValueWeb {
  const trimmed = raw.trim();
  if (!trimmed) return { kind: 'null' };
  const unquoted = unquoteYamlOrIniString(trimmed);
  if (unquoted !== null) return { kind: 'string', value: unquoted };
  if (trimmed === 'null' || trimmed === 'Null' || trimmed === 'NULL' || trimmed === '~') {
    return { kind: 'null' };
  }
  if (trimmed === 'true' || trimmed === 'True' || trimmed === 'TRUE') {
    return { kind: 'bool', value: true };
  }
  if (trimmed === 'false' || trimmed === 'False' || trimmed === 'FALSE') {
    return { kind: 'bool', value: false };
  }
  const num = parseCanonicalNumber(trimmed, true, true);
  if (num !== null) return { kind: 'number', value: num };
  return { kind: 'string', value: trimmed };
}

function parseYamlKey(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) throw new Error('Empty YAML mapping key');
  const unquoted = unquoteYamlOrIniString(trimmed);
  return unquoted !== null ? unquoted : trimmed;
}

function parseYamlInlineValue(raw: string, depth: number): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`YAML nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  const trimmed = stripYamlInlineComment(raw).trim();
  if (!trimmed) return { kind: 'null' };
  if (trimmed.startsWith('[')) {
    if (!trimmed.endsWith(']')) throw new Error('Unclosed YAML flow sequence');
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return { kind: 'array', value: [] };
    const parts = splitFlowItems(inner);
    return { kind: 'array', value: parts.map((p) => parseYamlInlineValue(p, depth + 1)) };
  }
  if (trimmed.startsWith('{')) {
    if (!trimmed.endsWith('}')) throw new Error('Unclosed YAML flow mapping');
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return { kind: 'object', value: new Map() };
    const parts = splitFlowItems(inner);
    const map = new Map<string, ConfigValueWeb>();
    for (const part of parts) {
      const colon = findYamlColonPos(part, true);
      if (colon < 0) throw new Error(`Invalid entry in YAML flow mapping: ${part}`);
      const key = parseYamlKey(part.slice(0, colon));
      map.set(key, parseYamlInlineValue(part.slice(colon + 1).trim(), depth + 1));
    }
    return { kind: 'object', value: map };
  }
  return parseYamlScalar(trimmed);
}

function lineIndentSpaces(raw: string): number {
  let count = 0;
  for (let i = 0; i < raw.length; i++) {
    if (raw[i] === ' ') count++;
    else if (raw[i] === '\t') throw new Error('Invalid tab indentation in YAML');
    else break;
  }
  return count;
}

function skipYamlTrivia(rawLines: string[], state: { cursor: number }): boolean {
  while (state.cursor < rawLines.length) {
    const t = rawLines[state.cursor].trim();
    if (!t || t.startsWith('#')) {
      state.cursor++;
      continue;
    }
    if (t === '...') {
      state.cursor = rawLines.length;
      return false;
    }
    return true;
  }
  return false;
}

function consumeYamlBlockScalar(
  rawLines: string[],
  state: { cursor: number },
  parentIndent: number,
  header: string,
): ConfigValueWeb {
  const body: string[] = [];
  let blockIndent: number | null = null;

  while (state.cursor < rawLines.length) {
    const raw = rawLines[state.cursor];
    if (!raw.trim()) {
      body.push('');
      state.cursor++;
      continue;
    }
    let ind = 0;
    while (ind < raw.length && raw[ind] === ' ') ind++;
    if (ind <= parentIndent) break;
    if (blockIndent === null) blockIndent = ind;
    body.push(raw.slice(Math.min(blockIndent, raw.length)));
    state.cursor++;
  }

  let trailingBlanks = 0;
  while (body.length > 0 && body[body.length - 1] === '') {
    body.pop();
    trailingBlanks++;
  }

  const isFolded = header.startsWith('>');
  let text: string;
  if (isFolded) {
    let folded = '';
    for (let i = 0; i < body.length; i++) {
      if (i > 0) {
        folded += body[i] === '' || body[i - 1] === '' ? '\n' : ' ';
      }
      folded += body[i];
    }
    text = folded;
  } else {
    text = body.join('\n');
  }

  if (header.endsWith('+')) {
    if (text.length > 0 || trailingBlanks > 0) {
      text += '\n' + '\n'.repeat(trailingBlanks);
    }
  } else if (!header.endsWith('-') && text.length > 0) {
    text += '\n';
  }

  return { kind: 'string', value: text };
}

function accumulateYamlFlowValue(
  firstPart: string,
  rawLines: string[],
  state: { cursor: number },
): string {
  let buf = firstPart;
  let bal = bracketBalance(buf, true);
  while (bal > 0 && state.cursor < rawLines.length) {
    const nextRaw = rawLines[state.cursor++].trim();
    if (!nextRaw || nextRaw.startsWith('#')) continue;
    const clean = stripYamlInlineComment(nextRaw).trim();
    if (clean) {
      buf += ` ${clean}`;
      bal += bracketBalance(clean, true);
    }
  }
  if (bal !== 0) throw new Error('Unbalanced brackets in YAML flow collection');
  return buf;
}

function parseYamlBlock(
  rawLines: string[],
  state: { cursor: number },
  expectedIndent: number,
  depth: number,
): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`YAML nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  if (!skipYamlTrivia(rawLines, state)) return { kind: 'null' };
  const trimmed = rawLines[state.cursor].trim();
  if (trimmed === '-' || trimmed.startsWith('- ')) {
    return parseYamlSequence(rawLines, state, expectedIndent, depth);
  }
  if (findYamlColonPos(trimmed, false) >= 0) {
    return parseYamlMapping(rawLines, state, expectedIndent, depth);
  }
  if (trimmed.startsWith('{') || trimmed.startsWith('[')) {
    const first = stripYamlInlineComment(trimmed).trim();
    state.cursor++;
    const combined = accumulateYamlFlowValue(first, rawLines, state);
    return parseYamlInlineValue(combined, depth + 1);
  }
  throw new Error(`Invalid YAML syntax near: ${trimmed}`);
}

function parseYamlMapping(
  rawLines: string[],
  state: { cursor: number },
  mappingIndent: number,
  depth: number,
): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`YAML nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  const map = new Map<string, ConfigValueWeb>();

  while (skipYamlTrivia(rawLines, state)) {
    const raw = rawLines[state.cursor];
    const trimmed = raw.trim();
    if (trimmed === '---') break;
    const indent = lineIndentSpaces(raw);
    if (indent < mappingIndent) break;
    if (indent > mappingIndent) {
      throw new Error(`Unexpected YAML indentation at: ${trimmed}`);
    }
    if (trimmed === '-' || trimmed.startsWith('- ')) break;

    const colon = findYamlColonPos(trimmed, false);
    if (colon < 0) throw new Error(`Expected YAML key:value mapping near: ${trimmed}`);
    const key = parseYamlKey(trimmed.slice(0, colon));
    const afterColon = trimmed.slice(colon + 1).trim();
    const valStripped = stripYamlInlineComment(afterColon).trim();
    state.cursor++;

    let value: ConfigValueWeb;
    if (!valStripped) {
      if (skipYamlTrivia(rawLines, state)) {
        const nextRaw = rawLines[state.cursor];
        const nextTrimmed = nextRaw.trim();
        const nextIndent = lineIndentSpaces(nextRaw);
        if (nextIndent > mappingIndent) {
          value = parseYamlBlock(rawLines, state, nextIndent, depth + 1);
        } else if (
          nextIndent === mappingIndent &&
          (nextTrimmed === '-' || nextTrimmed.startsWith('- '))
        ) {
          value = parseYamlSequence(rawLines, state, mappingIndent, depth + 1);
        } else {
          value = { kind: 'null' };
        }
      } else {
        value = { kind: 'null' };
      }
    } else if (isYamlBlockScalarHeader(valStripped)) {
      value = consumeYamlBlockScalar(rawLines, state, mappingIndent, valStripped);
    } else if (valStripped.startsWith('[') || valStripped.startsWith('{')) {
      const combined = accumulateYamlFlowValue(valStripped, rawLines, state);
      value = parseYamlInlineValue(combined, depth + 1);
    } else {
      value = parseYamlInlineValue(valStripped, depth + 1);
    }

    map.set(key, value);
  }

  return { kind: 'object', value: map };
}

function parseYamlSequence(
  rawLines: string[],
  state: { cursor: number },
  seqIndent: number,
  depth: number,
): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`YAML nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  const items: ConfigValueWeb[] = [];

  while (skipYamlTrivia(rawLines, state)) {
    const raw = rawLines[state.cursor];
    const trimmed = raw.trim();
    if (trimmed === '---') break;
    const indent = lineIndentSpaces(raw);
    if (indent < seqIndent) break;
    if (indent > seqIndent) {
      throw new Error(`Unexpected indentation in YAML sequence: ${trimmed}`);
    }
    if (trimmed !== '-' && !trimmed.startsWith('- ')) break;

    const restRaw = trimmed.slice(1);
    let extraSpaces = 0;
    while (extraSpaces < restRaw.length && restRaw[extraSpaces] === ' ') extraSpaces++;
    const rest = restRaw.trim();
    const contentIndent = seqIndent + 1 + Math.max(1, extraSpaces);
    state.cursor++;

    if (!rest) {
      if (skipYamlTrivia(rawLines, state)) {
        const nextIndent = lineIndentSpaces(rawLines[state.cursor]);
        if (nextIndent > seqIndent) {
          items.push(parseYamlBlock(rawLines, state, nextIndent, depth + 1));
          continue;
        }
      }
      items.push({ kind: 'null' });
      continue;
    }

    const colon = findYamlColonPos(rest, false);
    if (colon >= 0) {
      const firstKey = parseYamlKey(rest.slice(0, colon));
      const afterColon = stripYamlInlineComment(rest.slice(colon + 1).trim()).trim();

      let firstVal: ConfigValueWeb;
      if (!afterColon) {
        if (skipYamlTrivia(rawLines, state)) {
          const nextRaw = rawLines[state.cursor];
          const nextTrimmed = nextRaw.trim();
          const nextIndent = lineIndentSpaces(nextRaw);
          if (nextIndent > contentIndent) {
            firstVal = parseYamlBlock(rawLines, state, nextIndent, depth + 2);
          } else if (
            nextIndent === contentIndent &&
            (nextTrimmed === '-' || nextTrimmed.startsWith('- '))
          ) {
            firstVal = parseYamlSequence(rawLines, state, contentIndent, depth + 2);
          } else {
            firstVal = { kind: 'null' };
          }
        } else {
          firstVal = { kind: 'null' };
        }
      } else if (isYamlBlockScalarHeader(afterColon)) {
        firstVal = consumeYamlBlockScalar(rawLines, state, contentIndent, afterColon);
      } else if (afterColon.startsWith('[') || afterColon.startsWith('{')) {
        const combined = accumulateYamlFlowValue(afterColon, rawLines, state);
        firstVal = parseYamlInlineValue(combined, depth + 2);
      } else {
        firstVal = parseYamlInlineValue(afterColon, depth + 2);
      }

      const entryMap = new Map<string, ConfigValueWeb>();
      entryMap.set(firstKey, firstVal);

      if (skipYamlTrivia(rawLines, state)) {
        const nextIndent = lineIndentSpaces(rawLines[state.cursor]);
        const nextTrimmed = rawLines[state.cursor].trim();
        if (nextIndent === contentIndent && nextTrimmed !== '-' && !nextTrimmed.startsWith('- ')) {
          const more = parseYamlMapping(rawLines, state, contentIndent, depth + 1);
          if (more.kind === 'object') {
            for (const [k, v] of more.value.entries()) entryMap.set(k, v);
          }
        }
      }
      items.push({ kind: 'object', value: entryMap });
    } else if (isYamlBlockScalarHeader(rest)) {
      items.push(consumeYamlBlockScalar(rawLines, state, seqIndent, rest));
    } else if (rest.startsWith('[') || rest.startsWith('{')) {
      const clean = stripYamlInlineComment(rest).trim();
      const combined = accumulateYamlFlowValue(clean, rawLines, state);
      items.push(parseYamlInlineValue(combined, depth + 1));
    } else {
      items.push(parseYamlInlineValue(rest, depth + 1));
    }
  }

  return { kind: 'array', value: items };
}

function parseYamlConfig(text: string): ConfigValueWeb {
  const cleaned = text.replace(/^\uFEFF/, '');
  if (!cleaned.trim()) throw new Error('Empty YAML document');
  const norm = cleaned.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const rawLines = norm.split('\n');
  const state = { cursor: 0 };

  while (state.cursor < rawLines.length) {
    const t = rawLines[state.cursor].trim();
    if (!t || t.startsWith('#')) {
      state.cursor++;
      continue;
    }
    if (t === '---') {
      state.cursor++;
      break;
    }
    break;
  }

  if (!skipYamlTrivia(rawLines, state)) {
    throw new Error('Empty YAML document');
  }

  const firstIndent = lineIndentSpaces(rawLines[state.cursor]);
  const root = parseYamlBlock(rawLines, state, firstIndent, 0);

  if (skipYamlTrivia(rawLines, state)) {
    const rem = rawLines[state.cursor].trim();
    if (rem !== '---') {
      throw new Error(`Unexpected trailing YAML content: ${rem}`);
    }
  }

  if (root.kind !== 'object' && root.kind !== 'array') {
    throw new Error('YAML root must be a mapping or sequence');
  }
  return root;
}

// ============================================================================
// 3. TOML Parser
// ============================================================================

function stripTomlInlineComment(s: string): string {
  let quote: string | null = null;
  let escaped = false;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '#') {
      return s.slice(0, i).trimEnd();
    }
  }
  if (quote !== null) throw new Error('Unclosed quoted string in TOML');
  return s.trimEnd();
}

function parseTomlKeyPath(raw: string): string[] {
  const s = raw.trim();
  if (!s) throw new Error('Empty TOML key');
  const len = s.length;
  const segments: string[] = [];
  let i = 0;

  while (i < len) {
    while (i < len && isAsciiWsChar(s[i])) i++;
    if (i >= len) throw new Error(`Trailing dot in TOML key path: ${raw}`);

    let seg: string;
    if (s[i] === '"') {
      i++;
      const start = i;
      let escaped = false;
      let close = -1;
      while (i < len) {
        if (escaped) escaped = false;
        else if (s[i] === '\\') escaped = true;
        else if (s[i] === '"') {
          close = i;
          i++;
          break;
        }
        i++;
      }
      if (close < 0) throw new Error(`Unclosed quote in TOML key: ${raw}`);
      seg = unescapeDoubleQuoted(s.slice(start, close));
    } else if (s[i] === "'") {
      i++;
      const start = i;
      let close = -1;
      while (i < len) {
        if (s[i] === "'") {
          close = i;
          i++;
          break;
        }
        i++;
      }
      if (close < 0) throw new Error(`Unclosed literal quote in TOML key: ${raw}`);
      seg = s.slice(start, close);
    } else {
      const start = i;
      while (i < len && !isAsciiWsChar(s[i]) && s[i] !== '.') i++;
      const bare = s.slice(start, i);
      if (!bare || !/^[A-Za-z0-9_-]+$/.test(bare)) {
        throw new Error(`Invalid bare TOML key segment: ${bare}`);
      }
      seg = bare;
    }
    segments.push(seg);

    while (i < len && isAsciiWsChar(s[i])) i++;
    if (i < len) {
      if (s[i] === '.') {
        i++;
        if (i >= len) throw new Error(`Trailing dot in TOML key path: ${raw}`);
      } else {
        throw new Error(`Unexpected token in TOML key path: ${raw}`);
      }
    }
  }

  if (segments.length === 0) throw new Error('Empty TOML key path');
  return segments;
}

function isTomlDatetimeLiteral(s: string): boolean {
  return /^\d{4}-\d{2}-\d{2}/.test(s) || /^\d{2}:\d{2}:\d{2}/.test(s);
}

function unescapeTomlMultilineBasic(inner: string): string {
  const body = inner.startsWith('\r\n')
    ? inner.slice(2)
    : inner.startsWith('\n')
      ? inner.slice(1)
      : inner;
  let pre = '';
  let i = 0;
  while (i < body.length) {
    if (body[i] === '\\') {
      let j = i + 1;
      let sawNewline = false;
      while (j < body.length && isAsciiWsChar(body[j])) {
        if (body[j] === '\n') sawNewline = true;
        j++;
      }
      if (sawNewline) {
        i = j;
        continue;
      }
      if (i + 1 < body.length) {
        pre += body[i] + body[i + 1];
        i += 2;
        continue;
      }
    }
    pre += body[i++];
  }
  return unescapeDoubleQuoted(pre);
}

function insertNestedObjectPath(
  target: Map<string, ConfigValueWeb>,
  segments: string[],
  value: ConfigValueWeb,
): void {
  if (segments.length === 0) throw new Error('Empty key path');
  if (segments.length > MAX_CONFIG_DEPTH) {
    throw new Error(`Nested key path exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  let cur = target;
  for (let i = 0; i < segments.length - 1; i++) {
    const seg = segments[i];
    let existing = cur.get(seg);
    if (!existing) {
      existing = { kind: 'object', value: new Map() };
      cur.set(seg, existing);
    }
    if (existing.kind !== 'object') {
      throw new Error(`Key path conflict: '${seg}' is not a table/object`);
    }
    cur = existing.value;
  }
  cur.set(segments[segments.length - 1], value);
}

function navigateTomlTable(
  root: Map<string, ConfigValueWeb>,
  segments: string[],
  createArrayItem: boolean,
): Map<string, ConfigValueWeb> {
  if (segments.length === 0) return root;
  if (segments.length > MAX_CONFIG_DEPTH) {
    throw new Error(`TOML table path exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  let cur = root;
  for (let i = 0; i < segments.length - 1; i++) {
    const seg = segments[i];
    let existing = cur.get(seg);
    if (!existing) {
      existing = { kind: 'object', value: new Map() };
      cur.set(seg, existing);
    }
    if (existing.kind === 'object') {
      cur = existing.value;
    } else if (existing.kind === 'array') {
      const last = existing.value[existing.value.length - 1];
      if (!last || last.kind !== 'object') {
        throw new Error(`Cannot descend into non-table TOML array element at '${seg}'`);
      }
      cur = last.value;
    } else {
      throw new Error(`TOML table conflict: '${seg}' is already defined as a scalar`);
    }
  }

  const last = segments[segments.length - 1];
  if (createArrayItem) {
    let existing = cur.get(last);
    if (!existing) {
      existing = { kind: 'array', value: [] };
      cur.set(last, existing);
    }
    if (existing.kind !== 'array') {
      throw new Error(`Cannot redefine TOML key '${last}' as array-of-tables [[${last}]]`);
    }
    const obj: ConfigValueWeb = { kind: 'object', value: new Map() };
    existing.value.push(obj);
    return obj.value;
  }
  let existing = cur.get(last);
  if (!existing) {
    existing = { kind: 'object', value: new Map() };
    cur.set(last, existing);
  }
  if (existing.kind !== 'object') {
    throw new Error(`Cannot redefine TOML key '${last}' as table [${last}]`);
  }
  return existing.value;
}

function navigateExistingTomlArrayTail(
  root: Map<string, ConfigValueWeb>,
  segments: string[],
): Map<string, ConfigValueWeb> {
  let cur = root;
  for (let i = 0; i < segments.length - 1; i++) {
    const seg = segments[i];
    const existing = cur.get(seg);
    if (existing?.kind === 'object') {
      cur = existing.value;
    } else if (existing?.kind === 'array') {
      const tail = existing.value[existing.value.length - 1];
      if (!tail || tail.kind !== 'object') {
        throw new Error(`Missing TOML array table element at '${seg}'`);
      }
      cur = tail.value;
    } else {
      throw new Error(`Missing TOML parent table '${seg}'`);
    }
  }
  const last = segments[segments.length - 1];
  const entry = cur.get(last);
  if (!entry || entry.kind !== 'array') {
    throw new Error(`Missing TOML array-of-tables '${last}'`);
  }
  const tail = entry.value[entry.value.length - 1];
  if (!tail || tail.kind !== 'object') {
    throw new Error(`Empty TOML array-of-tables '${last}'`);
  }
  return tail.value;
}

function parseTomlValue(raw: string, depth: number): ConfigValueWeb {
  if (depth > MAX_CONFIG_DEPTH) {
    throw new Error(`TOML nesting depth exceeds safety limit (${MAX_CONFIG_DEPTH})`);
  }
  const trimmed = raw.trim();
  if (!trimmed) throw new Error('Empty TOML value');

  if (trimmed.startsWith('"""')) {
    if (trimmed.length < 6 || !trimmed.endsWith('"""')) {
      throw new Error('Unclosed multi-line TOML basic string');
    }
    return { kind: 'string', value: unescapeTomlMultilineBasic(trimmed.slice(3, -3)) };
  }
  if (trimmed.startsWith("'''")) {
    if (trimmed.length < 6 || !trimmed.endsWith("'''")) {
      throw new Error('Unclosed multi-line TOML literal string');
    }
    const inner = trimmed.slice(3, -3);
    const body = inner.startsWith('\r\n')
      ? inner.slice(2)
      : inner.startsWith('\n')
        ? inner.slice(1)
        : inner;
    return { kind: 'string', value: body };
  }
  if (trimmed.startsWith('[')) {
    if (!trimmed.endsWith(']')) throw new Error('Unclosed TOML array');
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return { kind: 'array', value: [] };
    const parts = splitFlowItems(inner);
    const items: ConfigValueWeb[] = [];
    for (const part of parts) {
      const clean = stripTomlInlineComment(part).trim();
      if (clean) items.push(parseTomlValue(clean, depth + 1));
    }
    return { kind: 'array', value: items };
  }
  if (trimmed.startsWith('{')) {
    if (!trimmed.endsWith('}')) throw new Error('Unclosed TOML inline table');
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return { kind: 'object', value: new Map() };
    const parts = splitFlowItems(inner);
    const table = new Map<string, ConfigValueWeb>();
    for (const part of parts) {
      const eq = findUnquotedChar(part, '=', false);
      if (eq < 0) throw new Error(`Missing '=' in TOML inline table entry: ${part}`);
      const keyPath = parseTomlKeyPath(part.slice(0, eq));
      const val = parseTomlValue(part.slice(eq + 1).trim(), depth + 1);
      insertNestedObjectPath(table, keyPath, val);
    }
    return { kind: 'object', value: table };
  }

  const clean = stripTomlInlineComment(trimmed).trim();
  if (!clean) throw new Error('Missing TOML value');
  if (clean.startsWith('"')) {
    if (clean.length < 2 || !clean.endsWith('"')) throw new Error('Unclosed TOML basic string');
    return { kind: 'string', value: unescapeDoubleQuoted(clean.slice(1, -1)) };
  }
  if (clean.startsWith("'")) {
    if (clean.length < 2 || !clean.endsWith("'")) throw new Error('Unclosed TOML literal string');
    return { kind: 'string', value: clean.slice(1, -1) };
  }
  if (clean === 'true') return { kind: 'bool', value: true };
  if (clean === 'false') return { kind: 'bool', value: false };
  if (
    clean === 'inf' ||
    clean === '+inf' ||
    clean === '-inf' ||
    clean === 'nan' ||
    clean === '+nan' ||
    clean === '-nan'
  ) {
    return { kind: 'string', value: clean };
  }
  const num = parseCanonicalNumber(clean, true, true);
  if (num !== null) return { kind: 'number', value: num };
  if (isTomlDatetimeLiteral(clean)) return { kind: 'string', value: clean };
  throw new Error(`Invalid TOML scalar value: ${clean}`);
}

function parseTomlConfig(text: string): ConfigValueWeb {
  const cleaned = text.replace(/^\uFEFF/, '');
  if (!cleaned.trim()) throw new Error('Empty TOML document');
  const norm = cleaned.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const rawLines = norm.split('\n');

  const root = new Map<string, ConfigValueWeb>();
  let activeTablePath: string[] = [];
  let activeIsArrayTail = false;
  let hasAny = false;

  for (let i = 0; i < rawLines.length; i++) {
    const trimmed = rawLines[i].trim();
    if (!trimmed || trimmed.startsWith('#')) continue;

    if (trimmed.startsWith('[[')) {
      const cleanHdr = stripTomlInlineComment(trimmed).trim();
      if (!cleanHdr.endsWith(']]') || cleanHdr.length < 4) {
        throw new Error(`Malformed TOML array-of-tables header: ${trimmed}`);
      }
      const segments = parseTomlKeyPath(cleanHdr.slice(2, -2));
      navigateTomlTable(root, segments, true);
      activeTablePath = segments;
      activeIsArrayTail = true;
      hasAny = true;
      continue;
    }

    if (trimmed.startsWith('[')) {
      const cleanHdr = stripTomlInlineComment(trimmed).trim();
      if (!cleanHdr.endsWith(']') || cleanHdr.length < 2) {
        throw new Error(`Malformed TOML table header: ${trimmed}`);
      }
      const segments = parseTomlKeyPath(cleanHdr.slice(1, -1));
      navigateTomlTable(root, segments, false);
      activeTablePath = segments;
      activeIsArrayTail = false;
      hasAny = true;
      continue;
    }

    const eq = findUnquotedChar(trimmed, '=', false);
    if (eq < 0) {
      throw new Error(`Invalid TOML line (expected key = value): ${trimmed}`);
    }
    const keyPath = parseTomlKeyPath(trimmed.slice(0, eq));
    let valBuf = trimmed.slice(eq + 1).trim();
    if (!valBuf) {
      throw new Error(`Missing value for TOML key '${keyPath.join('.')}'`);
    }

    if (valBuf.startsWith('"""') || valBuf.startsWith("'''")) {
      const delim = valBuf.startsWith('"""') ? '"""' : "'''";
      const closeRel = valBuf.indexOf(delim, 3);
      if (closeRel >= 0) {
        valBuf = valBuf.slice(0, closeRel + 3);
      } else {
        let closed = false;
        while (i + 1 < rawLines.length) {
          i++;
          valBuf += '\n';
          const closePos = rawLines[i].indexOf(delim);
          if (closePos >= 0) {
            valBuf += rawLines[i].slice(0, closePos + 3);
            closed = true;
            break;
          }
          valBuf += rawLines[i];
        }
        if (!closed) throw new Error('Unclosed multi-line TOML string');
      }
    } else {
      valBuf = stripTomlInlineComment(valBuf).trim();
      let bal = bracketBalance(valBuf, false);
      while (bal > 0 && i + 1 < rawLines.length) {
        i++;
        const nextClean = stripTomlInlineComment(rawLines[i].trim()).trim();
        if (nextClean) {
          valBuf += ` ${nextClean}`;
          bal += bracketBalance(nextClean, false);
        }
      }
      if (bal !== 0) {
        throw new Error(`Unbalanced brackets in TOML value for key '${keyPath.join('.')}'`);
      }
    }

    const parsedVal = parseTomlValue(valBuf, 0);
    const targetMap =
      activeTablePath.length === 0
        ? root
        : activeIsArrayTail
          ? navigateExistingTomlArrayTail(root, activeTablePath)
          : navigateTomlTable(root, activeTablePath, false);
    insertNestedObjectPath(targetMap, keyPath, parsedVal);
    hasAny = true;
  }

  if (!hasAny) throw new Error('No TOML tables or key = value assignments found');
  return { kind: 'object', value: root };
}

// ============================================================================
// 4. INI Parser
// ============================================================================

function stripIniInlineComment(val: string): string {
  let quote: string | null = null;
  let escaped = false;
  let sawContent = false;
  for (let i = 0; i < val.length; i++) {
    const ch = val[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote !== null) {
      if (ch === '\\' && quote === '"') escaped = true;
      else if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      sawContent = true;
    } else if (sawContent && (ch === ';' || ch === '#') && i > 0 && isAsciiWsChar(val[i - 1])) {
      return val.slice(0, i).trimEnd();
    } else if (!isAsciiWsChar(ch)) {
      sawContent = true;
    }
  }
  return val.trimEnd();
}

function parseIniScalar(raw: string): ConfigValueWeb {
  const cleaned = stripIniInlineComment(raw).trim();
  if (!cleaned) return { kind: 'string', value: '' };
  const unquoted = unquoteYamlOrIniString(cleaned);
  if (unquoted !== null) return { kind: 'string', value: unquoted };
  const lower = cleaned.toLowerCase();
  if (lower === 'null' || lower === '~') return { kind: 'null' };
  if (lower === 'true') return { kind: 'bool', value: true };
  if (lower === 'false') return { kind: 'bool', value: false };
  const num = parseCanonicalNumber(cleaned, false, false);
  if (num !== null) return { kind: 'number', value: num };
  return { kind: 'string', value: cleaned };
}

function parseIniSectionSegments(rawSection: string): string[] {
  const trimmed = rawSection.trim();
  if (!trimmed) throw new Error('Empty INI section header');
  const unquoted = unquoteYamlOrIniString(trimmed);
  if (unquoted !== null) return [unquoted];
  const parts = trimmed
    .split('.')
    .map((s) => s.trim())
    .filter(Boolean);
  if (parts.length === 0) throw new Error(`Invalid INI section header: [${trimmed}]`);
  return parts;
}

function parseIniConfig(text: string): ConfigValueWeb {
  const cleaned = text.replace(/^\uFEFF/, '');
  if (!cleaned.trim()) throw new Error('Empty INI document');
  const norm = cleaned.replace(/\r\n/g, '\n').replace(/\r/g, '\n');

  const root = new Map<string, ConfigValueWeb>();
  let currentSection: string[] = [];
  let hasAny = false;

  for (const rawLine of norm.split('\n')) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith(';') || trimmed.startsWith('#')) continue;
    if (trimmed.startsWith('[') && trimmed.endsWith(']') && trimmed.length >= 2) {
      const segments = parseIniSectionSegments(trimmed.slice(1, -1));
      navigateTomlTable(root, segments, false);
      currentSection = segments;
      hasAny = true;
      continue;
    }

    let pos = findUnquotedChar(trimmed, '=', true);
    if (pos < 0) pos = findUnquotedChar(trimmed, ':', true);
    if (pos < 0) {
      throw new Error(`Invalid INI line (expected key = value): ${trimmed}`);
    }
    const rawKey = trimmed.slice(0, pos).trim();
    if (!rawKey) throw new Error('Empty key in INI assignment');
    const unquotedKey = unquoteYamlOrIniString(rawKey);
    const key = unquotedKey !== null ? unquotedKey : rawKey;
    const val = parseIniScalar(trimmed.slice(pos + 1).trim());

    const target =
      currentSection.length === 0 ? root : navigateTomlTable(root, currentSection, false);
    target.set(key, val);
    hasAny = true;
  }

  if (!hasAny) throw new Error('No INI sections or key = value assignments found');
  return { kind: 'object', value: root };
}

// ============================================================================
// Recursive Path-Level Diff & Top-Level Entry Point
// ============================================================================

function joinObjectPath(parent: string, key: string): string {
  if (/^[A-Za-z0-9_-]+$/.test(key)) {
    return parent ? `${parent}.${key}` : key;
  }
  const quoted = JSON.stringify(key);
  return parent ? `${parent}[${quoted}]` : `[${quoted}]`;
}

function joinIndexPath(parent: string, idx: number): string {
  return parent ? `${parent}[${idx}]` : `[${idx}]`;
}

function displayPath(path: string): string {
  return path || '$';
}

function diffConfigValues(
  path: string,
  left: ConfigValueWeb,
  right: ConfigValueWeb,
  depth: number,
  entries: CrossFormatDiffEntryWeb[],
): void {
  if (depth >= MAX_CONFIG_DEPTH) {
    const kind: CrossFormatChangeKindWeb = configValuesEqual(left, right)
      ? 'equal'
      : configTypeName(left) !== configTypeName(right)
        ? 'typeChanged'
        : 'modified';
    entries.push({
      path: displayPath(path),
      kind,
      leftValue: renderCompactJson(left),
      rightValue: renderCompactJson(right),
      leftType: configTypeName(left),
      rightType: configTypeName(right),
    });
    return;
  }

  if (left.kind === 'object' && right.kind === 'object') {
    if (left.value.size === 0 && right.value.size === 0) {
      entries.push({
        path: displayPath(path),
        kind: 'equal',
        leftValue: '{}',
        rightValue: '{}',
        leftType: 'object',
        rightType: 'object',
      });
      return;
    }
    const allKeys = Array.from(new Set([...left.value.keys(), ...right.value.keys()])).sort();
    for (const key of allKeys) {
      const childPath = joinObjectPath(path, key);
      const lv = left.value.get(key);
      const rv = right.value.get(key);
      if (lv && rv) {
        diffConfigValues(childPath, lv, rv, depth + 1, entries);
      } else if (lv) {
        entries.push({
          path: childPath,
          kind: 'removed',
          leftValue: renderCompactJson(lv),
          rightValue: null,
          leftType: configTypeName(lv),
          rightType: null,
        });
      } else if (rv) {
        entries.push({
          path: childPath,
          kind: 'added',
          leftValue: null,
          rightValue: renderCompactJson(rv),
          leftType: null,
          rightType: configTypeName(rv),
        });
      }
    }
    return;
  }

  if (left.kind === 'array' && right.kind === 'array') {
    if (left.value.length === 0 && right.value.length === 0) {
      entries.push({
        path: displayPath(path),
        kind: 'equal',
        leftValue: '[]',
        rightValue: '[]',
        leftType: 'array',
        rightType: 'array',
      });
      return;
    }
    const maxLen = Math.max(left.value.length, right.value.length);
    for (let i = 0; i < maxLen; i++) {
      const childPath = joinIndexPath(path, i);
      const lv = i < left.value.length ? left.value[i] : undefined;
      const rv = i < right.value.length ? right.value[i] : undefined;
      if (lv && rv) {
        diffConfigValues(childPath, lv, rv, depth + 1, entries);
      } else if (lv) {
        entries.push({
          path: childPath,
          kind: 'removed',
          leftValue: renderCompactJson(lv),
          rightValue: null,
          leftType: configTypeName(lv),
          rightType: null,
        });
      } else if (rv) {
        entries.push({
          path: childPath,
          kind: 'added',
          leftValue: null,
          rightValue: renderCompactJson(rv),
          leftType: null,
          rightType: configTypeName(rv),
        });
      }
    }
    return;
  }

  const lt = configTypeName(left);
  const rt = configTypeName(right);
  const kind: CrossFormatChangeKindWeb =
    lt !== rt ? 'typeChanged' : configValuesEqual(left, right) ? 'equal' : 'modified';
  entries.push({
    path: displayPath(path),
    kind,
    leftValue: renderCompactJson(left),
    rightValue: renderCompactJson(right),
    leftType: lt,
    rightType: rt,
  });
}

const DEFAULT_CROSS_FORMAT_DIFF_OPTS: TextDiffOptions = {
  algorithm: 'myers',
  whitespace: 'exact',
  ignoreCase: false,
  ignoreBlankLines: false,
  ignoreLineEndings: true,
  ignoreComments: false,
  ignoreNumbers: false,
  unimportantRegexes: [],
  computeInline: true,
};

/**
 * Compares two structured configuration documents across any pair among JSON, YAML, TOML,
 * and INI, producing key-sorted canonical JSON, path-level diff entries, and a side-by-side
 * `TextDiffResult`.
 */
export function compareCrossFormatConfigsWeb(
  leftText: string,
  rightText: string,
  leftFormat?: string | null,
  rightFormat?: string | null,
  leftHint?: string | null,
  rightHint?: string | null,
): CrossFormatCompareResultWeb {
  let leftParsed: { format: ConfigFormatWeb; value: ConfigValueWeb };
  try {
    leftParsed = parseConfigValueWeb(leftText, leftFormat, leftHint);
  } catch (err) {
    throw new Error(`Left config parse error: ${err instanceof Error ? err.message : String(err)}`);
  }

  let rightParsed: { format: ConfigFormatWeb; value: ConfigValueWeb };
  try {
    rightParsed = parseConfigValueWeb(rightText, rightFormat, rightHint);
  } catch (err) {
    throw new Error(
      `Right config parse error: ${err instanceof Error ? err.message : String(err)}`,
    );
  }

  const canonicalLeft = renderCanonicalJsonWeb(leftParsed.value);
  const canonicalRight = renderCanonicalJsonWeb(rightParsed.value);

  const entries: CrossFormatDiffEntryWeb[] = [];
  diffConfigValues('', leftParsed.value, rightParsed.value, 0, entries);

  let equalCount = 0;
  let addedCount = 0;
  let removedCount = 0;
  let modifiedCount = 0;
  let typeChangedCount = 0;
  for (const entry of entries) {
    if (entry.kind === 'equal') equalCount++;
    else if (entry.kind === 'added') addedCount++;
    else if (entry.kind === 'removed') removedCount++;
    else if (entry.kind === 'modified') modifiedCount++;
    else typeChangedCount++;
  }

  const textDiff = diffTextsWeb(canonicalLeft, canonicalRight, DEFAULT_CROSS_FORMAT_DIFF_OPTS);

  return {
    leftFormat: leftParsed.format,
    rightFormat: rightParsed.format,
    canonicalLeft,
    canonicalRight,
    equalCount,
    addedCount,
    removedCount,
    modifiedCount,
    typeChangedCount,
    entries,
    textDiff,
  };
}
