/**
 * Structural semantic code diff engine.
 *
 * Extracts hierarchical code symbols (functions, methods, classes, structs,
 * interfaces, traits, impl blocks, enums, rules, sections, statements) across
 * major programming, markup, stylesheet, configuration, and query languages,
 * with bit-for-bit algorithmic parity against the native diff engine.
 */

const FNV_OFFSET_BASIS = 0xcbf29ce484222325n;
const FNV_PRIME = 0x00000100000001b3n;
const FNV_MASK = 0xffffffffffffffffn;

export type SemanticSymbolKind =
  | 'function'
  | 'method'
  | 'class'
  | 'struct'
  | 'interface'
  | 'trait'
  | 'impl'
  | 'enum'
  | 'rule'
  | 'section'
  | 'statement';

export type SemanticChangeKind =
  | 'unchanged'
  | 'cosmeticOnly'
  | 'modified'
  | 'moved'
  | 'movedAndModified'
  | 'renamed'
  | 'added'
  | 'deleted';

export type SemanticLanguage =
  | 'typescript'
  | 'tsx'
  | 'javascript'
  | 'jsx'
  | 'rust'
  | 'python'
  | 'go'
  | 'java'
  | 'csharp'
  | 'cpp'
  | 'vue'
  | 'html'
  | 'css'
  | 'json'
  | 'yaml'
  | 'toml'
  | 'sql'
  | 'generic';

export interface SemanticLineRange {
  startLine: number;
  endLine: number;
}

export interface SemanticSymbol {
  id: string;
  kind: SemanticSymbolKind;
  name: string;
  qualifiedName: string;
  signature: string;
  startLine: number;
  endLine: number;
  bodyHash: string;
  rawHash: string;
  children: SemanticSymbol[];
}

export interface SemanticDiffEntry {
  id: string;
  kind: SemanticSymbolKind;
  name: string;
  leftName?: string | null;
  rightName?: string | null;
  qualifiedName: string;
  signature: string;
  change: SemanticChangeKind;
  leftRange: SemanticLineRange | null;
  rightRange: SemanticLineRange | null;
  leftBodyHash: string | null;
  rightBodyHash: string | null;
  depth: number;
  children: SemanticDiffEntry[];
}

export interface SemanticDiffSummary {
  totalSymbols: number;
  unchanged: number;
  cosmeticOnly: number;
  modified: number;
  moved: number;
  movedAndModified: number;
  renamed: number;
  added: number;
  deleted: number;
  meaningfulChanges: number;
}

export interface SemanticDiffResult {
  language: SemanticLanguage;
  leftSymbols: SemanticSymbol[];
  rightSymbols: SemanticSymbol[];
  entries: SemanticDiffEntry[];
  flatEntries: SemanticDiffEntry[];
  summary: SemanticDiffSummary;
}

type CommentStyle = 'c' | 'rust' | 'hash' | 'sql' | 'html';

interface BraceEvent {
  line: number;
  delta: number;
}

interface ScannedFile {
  codeLines: string[];
  lineStartDepths: number[];
  braceEvents: BraceEvent[];
}

const UTF8_ENCODER = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;

export function normalizeSemanticLanguage(language: string): SemanticLanguage {
  const lower = (language || '').trim().toLowerCase();
  const trimmed = lower.startsWith('.') ? lower.slice(1) : lower;
  switch (trimmed) {
    case 'typescript':
    case 'ts':
    case 'mts':
    case 'cts':
    case 'ets':
      return 'typescript';
    case 'tsx':
      return 'tsx';
    case 'javascript':
    case 'js':
    case 'mjs':
    case 'cjs':
      return 'javascript';
    case 'jsx':
      return 'jsx';
    case 'rust':
    case 'rs':
      return 'rust';
    case 'python':
    case 'py':
    case 'pyw':
      return 'python';
    case 'go':
    case 'golang':
      return 'go';
    case 'java':
      return 'java';
    case 'csharp':
    case 'cs':
    case 'c#':
      return 'csharp';
    case 'cpp':
    case 'c':
    case 'cc':
    case 'cxx':
    case 'c++':
    case 'h':
    case 'hpp':
    case 'hh':
      return 'cpp';
    case 'vue':
      return 'vue';
    case 'html':
    case 'htm':
      return 'html';
    case 'css':
    case 'scss':
    case 'less':
      return 'css';
    case 'json':
    case 'jsonc':
    case 'json5':
      return 'json';
    case 'yaml':
    case 'yml':
      return 'yaml';
    case 'toml':
      return 'toml';
    case 'sql':
      return 'sql';
    default:
      return 'generic';
  }
}

export function extractSemanticSymbols(text: string, language: string): SemanticSymbol[] {
  const lang = normalizeSemanticLanguage(language);
  const lines = splitLines(text);
  if (lines.length === 0) return [];

  let symbols: SemanticSymbol[];
  switch (lang) {
    case 'typescript':
    case 'tsx':
    case 'javascript':
    case 'jsx':
      symbols = extractJsTsSymbols(lines, lang, 0, null);
      break;
    case 'rust':
      symbols = extractRustSymbols(lines, 0, null);
      break;
    case 'python':
      symbols = extractPythonSymbols(lines, 0, lines.length, 0, null, false);
      break;
    case 'go':
      symbols = extractGoSymbols(lines);
      break;
    case 'java':
    case 'csharp':
      symbols = extractJavaCSharpSymbols(lines, lang);
      break;
    case 'cpp':
      symbols = extractCppSymbols(lines);
      break;
    case 'vue':
    case 'html':
      symbols = extractVueHtmlSymbols(lines, lang);
      break;
    case 'css':
      symbols = extractCssSymbols(lines, 0, null);
      break;
    case 'json':
      symbols = extractJsonSymbols(lines);
      break;
    case 'yaml':
      symbols = extractYamlSymbols(lines);
      break;
    case 'toml':
      symbols = extractTomlSymbols(lines);
      break;
    case 'sql':
      symbols = extractSqlSymbols(lines);
      break;
    default:
      symbols = extractGenericSymbols(lines);
      break;
  }

  assignSymbolIds(symbols, '');
  return symbols;
}

export function compareSemantic(
  leftText: string,
  rightText: string,
  language: string,
): SemanticDiffResult {
  const lang = normalizeSemanticLanguage(language);
  const leftSymbols = extractSemanticSymbols(leftText, lang);
  const rightSymbols = extractSemanticSymbols(rightText, lang);
  const entries = diffSymbolLists(leftSymbols, rightSymbols, 0);
  const flatEntries: SemanticDiffEntry[] = [];
  flattenEntries(entries, flatEntries);
  const summary = summarizeEntries(flatEntries);

  return {
    language: lang,
    leftSymbols,
    rightSymbols,
    entries,
    flatEntries,
    summary,
  };
}

/**
 * Filter semantic outline entries when hiding unchanged or cosmetic-only symbols.
 */
export function filterSemanticEntries(
  entries: readonly SemanticDiffEntry[],
  options: { hideUnchanged?: boolean; hideCosmeticOnly?: boolean } = {},
): SemanticDiffEntry[] {
  const { hideUnchanged = false, hideCosmeticOnly = false } = options;
  const out: SemanticDiffEntry[] = [];
  for (const entry of entries) {
    const filteredChildren = filterSemanticEntries(entry.children, options);
    const hiddenSelf =
      (hideUnchanged && entry.change === 'unchanged') ||
      (hideCosmeticOnly && entry.change === 'cosmeticOnly');
    if (!hiddenSelf || filteredChildren.length > 0) {
      out.push({
        ...entry,
        children: filteredChildren,
      });
    }
  }
  return out;
}

function splitLines(text: string): string[] {
  if (!text) return [];
  const normalized = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const lines = normalized.split('\n');
  if (lines.length > 0 && lines[lines.length - 1] === '') {
    lines.pop();
  }
  return lines;
}

function encodeUtf8Bytes(input: string): Uint8Array {
  if (UTF8_ENCODER) {
    return UTF8_ENCODER.encode(input);
  }
  const bytes: number[] = [];
  for (let i = 0; i < input.length; i++) {
    let cp = input.charCodeAt(i);
    if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < input.length) {
      const lo = input.charCodeAt(i + 1);
      if (lo >= 0xdc00 && lo <= 0xdfff) {
        cp = ((cp - 0xd800) << 10) + (lo - 0xdc00) + 0x10000;
        i++;
      }
    }
    if (cp < 0x80) {
      bytes.push(cp);
    } else if (cp < 0x800) {
      bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    } else if (cp < 0x10000) {
      bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    } else {
      bytes.push(
        0xf0 | (cp >> 18),
        0x80 | ((cp >> 12) & 0x3f),
        0x80 | ((cp >> 6) & 0x3f),
        0x80 | (cp & 0x3f),
      );
    }
  }
  return new Uint8Array(bytes);
}

export function fnv1a64Hex(input: string): string {
  const bytes = encodeUtf8Bytes(input);
  let hash = FNV_OFFSET_BASIS;
  for (let i = 0; i < bytes.length; i++) {
    hash ^= BigInt(bytes[i]);
    hash = (hash * FNV_PRIME) & FNV_MASK;
  }
  return hash.toString(16).padStart(16, '0');
}

function commentStyleFor(lang: SemanticLanguage): CommentStyle {
  switch (lang) {
    case 'rust':
      return 'rust';
    case 'python':
    case 'yaml':
    case 'toml':
      return 'hash';
    case 'sql':
      return 'sql';
    case 'html':
    case 'vue':
      return 'html';
    default:
      return 'c';
  }
}

function allowsBacktickString(lang: SemanticLanguage): boolean {
  return (
    lang === 'typescript' ||
    lang === 'tsx' ||
    lang === 'javascript' ||
    lang === 'jsx' ||
    lang === 'go'
  );
}

function isRustCharLiteral(chars: string[], idx: number): number | null {
  if (idx + 2 >= chars.length || chars[idx] !== "'") return null;
  if (chars[idx + 1] === '\\') {
    if (idx + 3 < chars.length && chars[idx + 2] === 'u' && chars[idx + 3] === '{') {
      let j = idx + 4;
      while (j < chars.length && chars[j] !== '}' && j - idx < 16) j++;
      if (j + 1 < chars.length && chars[j] === '}' && chars[j + 1] === "'") {
        return j + 1;
      }
      return null;
    }
    if (idx + 3 < chars.length && chars[idx + 3] === "'") {
      return idx + 3;
    }
    return null;
  }
  if (chars[idx + 1] !== "'" && chars[idx + 1] !== '\n' && chars[idx + 2] === "'") {
    return idx + 2;
  }
  return null;
}

function isWordChar(ch: string): boolean {
  if (!ch) return false;
  return ch === '_' || ch === '$' || /[\p{L}\p{N}]/u.test(ch);
}

function isAlphaChar(ch: string): boolean {
  if (!ch) return false;
  return /\p{L}/u.test(ch);
}

function isWhitespaceChar(ch: string): boolean {
  return /\s/.test(ch);
}

function stripCommentsPreserveLines(text: string, lang: SemanticLanguage): string {
  const style = commentStyleFor(lang);
  const backtick = allowsBacktickString(lang);
  const chars = Array.from(text);
  const len = chars.length;
  let out = '';
  let i = 0;

  while (i < len) {
    const ch = chars[i];
    if (style === 'c' || style === 'rust') {
      if (ch === '/' && i + 1 < len && chars[i + 1] === '/') {
        i += 2;
        while (i < len && chars[i] !== '\n') i++;
        continue;
      }
      if (ch === '/' && i + 1 < len && chars[i + 1] === '*') {
        let depth = 1;
        i += 2;
        while (i < len && depth > 0) {
          if (chars[i] === '\n') {
            out += '\n';
            i++;
          } else if (style === 'rust' && chars[i] === '/' && i + 1 < len && chars[i + 1] === '*') {
            depth++;
            i += 2;
          } else if (chars[i] === '*' && i + 1 < len && chars[i + 1] === '/') {
            depth--;
            i += 2;
          } else {
            i++;
          }
        }
        out += ' ';
        continue;
      }
      if (ch === '"' || (backtick && ch === '`')) {
        const quote = ch;
        out += ch;
        i++;
        while (i < len) {
          const c = chars[i++];
          out += c;
          if (c === '\\' && quote !== '`' && i < len) {
            out += chars[i++];
          } else if (c === quote) {
            break;
          }
        }
        continue;
      }
      if (ch === "'") {
        if (style === 'rust') {
          const endIdx = isRustCharLiteral(chars, i);
          if (endIdx !== null) {
            for (let k = i; k <= endIdx; k++) out += chars[k];
            i = endIdx + 1;
            continue;
          }
          out += ch;
          i++;
          continue;
        }
        out += ch;
        i++;
        while (i < len) {
          const c = chars[i++];
          out += c;
          if (c === '\\' && i < len) {
            out += chars[i++];
          } else if (c === "'" || c === '\n') {
            break;
          }
        }
        continue;
      }
      out += ch;
      i++;
    } else if (style === 'hash') {
      if ((ch === '"' || ch === "'") && i + 2 < len && chars[i + 1] === ch && chars[i + 2] === ch) {
        const q = ch;
        out += q + q + q;
        i += 3;
        while (i < len) {
          if (chars[i] === '\\' && i + 1 < len) {
            out += chars[i] + chars[i + 1];
            i += 2;
          } else if (chars[i] === q && i + 2 < len && chars[i + 1] === q && chars[i + 2] === q) {
            out += q + q + q;
            i += 3;
            break;
          } else {
            out += chars[i++];
          }
        }
        continue;
      }
      if (ch === '"' || ch === "'") {
        const quote = ch;
        out += ch;
        i++;
        while (i < len) {
          const c = chars[i++];
          out += c;
          if (c === '\\' && i < len) {
            out += chars[i++];
          } else if (c === quote || c === '\n') {
            break;
          }
        }
        continue;
      }
      if (ch === '#') {
        while (i < len && chars[i] !== '\n') i++;
        continue;
      }
      out += ch;
      i++;
    } else if (style === 'sql') {
      if (ch === '-' && i + 1 < len && chars[i + 1] === '-') {
        i += 2;
        while (i < len && chars[i] !== '\n') i++;
        continue;
      }
      if (ch === '/' && i + 1 < len && chars[i + 1] === '*') {
        i += 2;
        while (i < len) {
          if (chars[i] === '\n') {
            out += '\n';
            i++;
          } else if (chars[i] === '*' && i + 1 < len && chars[i + 1] === '/') {
            i += 2;
            break;
          } else {
            i++;
          }
        }
        out += ' ';
        continue;
      }
      if (ch === "'" || ch === '"') {
        const quote = ch;
        out += ch;
        i++;
        while (i < len) {
          const c = chars[i++];
          out += c;
          if (c === quote) {
            if (i < len && chars[i] === quote) {
              out += chars[i++];
            } else {
              break;
            }
          }
        }
        continue;
      }
      out += ch;
      i++;
    } else {
      if (ch === '<' && i + 3 < len && chars[i + 1] === '!' && chars[i + 2] === '-' && chars[i + 3] === '-') {
        i += 4;
        while (i < len) {
          if (chars[i] === '\n') {
            out += '\n';
            i++;
          } else if (chars[i] === '-' && i + 2 < len && chars[i + 1] === '-' && chars[i + 2] === '>') {
            i += 3;
            break;
          } else {
            i++;
          }
        }
        out += ' ';
        continue;
      }
      if (ch === '"' || ch === "'") {
        const quote = ch;
        out += ch;
        i++;
        while (i < len) {
          const c = chars[i++];
          out += c;
          if (c === quote || c === '\n') break;
        }
        continue;
      }
      out += ch;
      i++;
    }
  }

  return out;
}

function lexCanonicalTokens(stripped: string, lang: SemanticLanguage): string[] {
  const chars = Array.from(stripped);
  const len = chars.length;
  const style = commentStyleFor(lang);
  const backtick = allowsBacktickString(lang);
  const tokens: string[] = [];
  let i = 0;

  while (i < len) {
    const ch = chars[i];
    if (isWhitespaceChar(ch)) {
      i++;
      continue;
    }
    if (
      style === 'hash' &&
      (ch === '"' || ch === "'") &&
      i + 2 < len &&
      chars[i + 1] === ch &&
      chars[i + 2] === ch
    ) {
      const q = ch;
      let lit = q + q + q;
      i += 3;
      while (i < len) {
        if (chars[i] === '\\' && i + 1 < len) {
          lit += chars[i] + chars[i + 1];
          i += 2;
        } else if (chars[i] === q && i + 2 < len && chars[i + 1] === q && chars[i + 2] === q) {
          lit += q + q + q;
          i += 3;
          break;
        } else {
          lit += chars[i++];
        }
      }
      tokens.push(lit);
      continue;
    }
    if (ch === '"' || (backtick && ch === '`')) {
      const quote = ch;
      let lit = ch;
      i++;
      while (i < len) {
        const c = chars[i++];
        lit += c;
        if (c === '\\' && quote !== '`' && i < len) {
          lit += chars[i++];
        } else if (c === quote) {
          break;
        }
      }
      tokens.push(lit);
      continue;
    }
    if (ch === "'") {
      if (style === 'rust') {
        const endIdx = isRustCharLiteral(chars, i);
        if (endIdx !== null) {
          tokens.push(chars.slice(i, endIdx + 1).join(''));
          i = endIdx + 1;
          continue;
        }
        tokens.push("'");
        i++;
        continue;
      }
      let lit = ch;
      i++;
      while (i < len) {
        const c = chars[i++];
        lit += c;
        if (style === 'sql' && c === "'" && i < len && chars[i] === "'") {
          lit += chars[i++];
        } else if (style !== 'sql' && c === '\\' && i < len) {
          lit += chars[i++];
        } else if (c === "'" || c === '\n') {
          break;
        }
      }
      tokens.push(lit);
      continue;
    }
    if (isWordChar(ch)) {
      const start = i;
      i++;
      while (i < len && isWordChar(chars[i])) i++;
      tokens.push(chars.slice(start, i).join(''));
      continue;
    }
    tokens.push(ch);
    i++;
  }

  return tokens;
}

function measureIndent(line: string): number {
  let indent = 0;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === ' ') indent++;
    else if (ch === '\t') indent += 4;
    else break;
  }
  return indent;
}

function normalizeSymbolHeaderTokens(
  tokens: string[],
  symbolName: string,
  lang: SemanticLanguage,
  kind: SemanticSymbolKind,
): void {
  if (!symbolName || tokens.length === 0) return;
  if (lang === 'css' && kind === 'rule' && !symbolName.startsWith('@')) {
    const bracePos = tokens.indexOf('{');
    if (bracePos >= 0) {
      tokens.splice(0, bracePos, '$SYM');
    }
    return;
  }
  const parts = symbolName.split(/[.: ]/);
  const leafName = parts[parts.length - 1] || symbolName;
  let limit = tokens.length;
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i] === '{' || tokens[i] === ';') {
      limit = i;
      break;
    }
  }
  const quotedName = `"${leafName}"`;
  for (let i = 0; i < limit; i++) {
    if (tokens[i] === symbolName || tokens[i] === leafName || tokens[i] === quotedName) {
      tokens[i] = '$SYM';
      break;
    }
  }
}

function computeHashes(
  lines: string[],
  startIdx: number,
  endIdx: number,
  symbolName: string,
  lang: SemanticLanguage,
  kind: SemanticSymbolKind,
): [string, string] {
  const rawSlice = lines.slice(startIdx, endIdx + 1).join('\n');
  const rawHash = fnv1a64Hex(rawSlice);
  const stripped = stripCommentsPreserveLines(rawSlice, lang);

  if (lang === 'python') {
    const strippedLines = splitLines(stripped);
    const allTokens: string[] = [];
    const indentStack: number[] = [];
    let headerDone = false;
    for (const sline of strippedLines) {
      if (!sline.trim()) continue;
      const indent = measureIndent(sline);
      const lineTokens = lexCanonicalTokens(sline, lang);
      if (lineTokens.length === 0) continue;
      if (!headerDone) {
        normalizeSymbolHeaderTokens(lineTokens, symbolName, lang, kind);
        indentStack.push(indent);
        headerDone = true;
      } else {
        const top = indentStack[indentStack.length - 1] ?? 0;
        if (indent > top) {
          indentStack.push(indent);
          allTokens.push('$INDENT');
        } else {
          while (indentStack.length > 1 && indent < (indentStack[indentStack.length - 1] ?? 0)) {
            indentStack.pop();
            allTokens.push('$DEDENT');
          }
        }
      }
      allTokens.push(...lineTokens);
    }
    while (indentStack.length > 1) {
      indentStack.pop();
      allTokens.push('$DEDENT');
    }
    return [fnv1a64Hex(allTokens.join('\x1f')), rawHash];
  }

  const tokens = lexCanonicalTokens(stripped, lang);
  normalizeSymbolHeaderTokens(tokens, symbolName, lang, kind);
  return [fnv1a64Hex(tokens.join('\x1f')), rawHash];
}

function cleanSignature(line: string): string {
  const trimmed = line.trim().replace(/\{+$/, '').trim();
  return trimmed.replace(/\s+/g, ' ');
}

function scanBraceFile(lines: string[], lang: SemanticLanguage): ScannedFile {
  const style = commentStyleFor(lang);
  const backtick = allowsBacktickString(lang);
  const codeLines: string[] = [];
  const lineStartDepths: number[] = [];
  const braceEvents: BraceEvent[] = [];
  let blockCommentDepth = 0;
  let inBacktick = false;
  let depth = 0;

  for (let lineIdx = 0; lineIdx < lines.length; lineIdx++) {
    lineStartDepths.push(depth);
    const chars = Array.from(lines[lineIdx]);
    const len = chars.length;
    let code = '';
    let i = 0;

    while (i < len) {
      const ch = chars[i];
      if (blockCommentDepth > 0) {
        if (style === 'rust' && ch === '/' && i + 1 < len && chars[i + 1] === '*') {
          blockCommentDepth++;
          i += 2;
        } else if (ch === '*' && i + 1 < len && chars[i + 1] === '/') {
          blockCommentDepth--;
          i += 2;
          code += ' ';
        } else {
          i++;
        }
        continue;
      }
      if (inBacktick) {
        if (ch === '\\' && i + 1 < len) {
          i += 2;
        } else if (ch === '`') {
          inBacktick = false;
          code += '`';
          i++;
        } else {
          i++;
        }
        continue;
      }
      if (ch === '/' && i + 1 < len && chars[i + 1] === '/') {
        break;
      }
      if (ch === '/' && i + 1 < len && chars[i + 1] === '*') {
        blockCommentDepth = 1;
        i += 2;
        continue;
      }
      if (backtick && ch === '`') {
        inBacktick = true;
        code += '`';
        i++;
        continue;
      }
      if (ch === '"') {
        code += '"';
        i++;
        while (i < len) {
          const c = chars[i++];
          if (c === '\\' && i < len) {
            i++;
          } else if (c === '"') {
            code += '"';
            break;
          }
        }
        continue;
      }
      if (ch === "'") {
        if (style === 'rust') {
          const endIdx = isRustCharLiteral(chars, i);
          if (endIdx !== null) {
            code += "''";
            i = endIdx + 1;
            continue;
          }
          code += "'";
          i++;
          continue;
        }
        code += "'";
        i++;
        while (i < len) {
          const c = chars[i++];
          if (c === '\\' && i < len) {
            i++;
          } else if (c === "'") {
            code += "'";
            break;
          }
        }
        continue;
      }
      if (ch === '{') {
        depth++;
        braceEvents.push({ line: lineIdx, delta: 1 });
      } else if (ch === '}') {
        depth--;
        braceEvents.push({ line: lineIdx, delta: -1 });
      }
      code += ch;
      i++;
    }
    codeLines.push(code);
  }

  return { codeLines, lineStartDepths, braceEvents };
}

function findBraceBlockEnd(
  scanned: ScannedFile,
  startLine: number,
  limitLine: number,
): [number, number] | null {
  let openLine: number | null = null;
  let openEventIdx: number | null = null;

  for (let idx = 0; idx < scanned.braceEvents.length; idx++) {
    const ev = scanned.braceEvents[idx];
    if (ev.line < startLine) continue;
    if (ev.line > limitLine) break;
    if (ev.delta === 1) {
      let hasSemiBefore = false;
      for (let l = startLine; l <= ev.line; l++) {
        const code = scanned.codeLines[l];
        const seg = l === ev.line ? code.split('{')[0] : code;
        if (seg.includes(';')) {
          hasSemiBefore = true;
          break;
        }
      }
      if (hasSemiBefore) return null;
      openLine = ev.line;
      openEventIdx = idx;
      break;
    }
  }

  if (openLine === null || openEventIdx === null) return null;
  let depth = 0;
  for (let idx = openEventIdx; idx < scanned.braceEvents.length; idx++) {
    const ev = scanned.braceEvents[idx];
    if (ev.line > limitLine) break;
    depth += ev.delta;
    if (depth === 0) {
      return [openLine, ev.line];
    }
  }
  return [openLine, limitLine];
}

function findStatementEnd(scanned: ScannedFile, startLine: number, limitLine: number): number {
  const baseDepth = scanned.lineStartDepths[startLine];
  let parenDepth = 0;
  let braceDepth = baseDepth;
  for (let idx = startLine; idx <= limitLine; idx++) {
    const code = scanned.codeLines[idx];
    for (let c = 0; c < code.length; c++) {
      const ch = code[c];
      if (ch === '(') parenDepth++;
      else if (ch === ')') parenDepth = Math.max(0, parenDepth - 1);
      else if (ch === '{') braceDepth++;
      else if (ch === '}') braceDepth--;
      else if (ch === ';' && parenDepth === 0 && braceDepth <= baseDepth) return idx;
    }
  }
  return startLine;
}

function firstIdentIn(s: string): string | null {
  const chars = Array.from(s);
  let i = 0;
  while (i < chars.length) {
    const ch = chars[i];
    if (isAlphaChar(ch) || ch === '_' || ch === '$') {
      const start = i;
      i++;
      while (i < chars.length && isWordChar(chars[i])) i++;
      return chars.slice(start, i).join('');
    }
    i++;
  }
  return null;
}

function stripKeyword(s: string, kw: string): string | null {
  if (!s.startsWith(kw)) return null;
  const rest = s.slice(kw.length);
  const next = rest.length > 0 ? Array.from(rest)[0] : '';
  if (!next || !isWordChar(next)) {
    return rest.trimStart();
  }
  return null;
}

function stripLeadingKeywords(input: string, keywords: readonly string[]): string {
  let s = input;
  let progress = true;
  while (progress) {
    s = s.trimStart();
    progress = false;
    for (const kw of keywords) {
      const next = stripKeyword(s, kw);
      if (next !== null) {
        s = next;
        progress = true;
        break;
      }
    }
  }
  return s.trimStart();
}

function stripRustVisibility(input: string): string {
  const s = input.trimStart();
  if (s.startsWith('pub')) {
    const rest = s.slice(3);
    const restTrimmed = rest.trimStart();
    if (restTrimmed.startsWith('(')) {
      const close = restTrimmed.indexOf(')');
      if (close >= 0) {
        return restTrimmed.slice(close + 1).trimStart();
      }
    }
    if (rest.length > 0 && isWhitespaceChar(rest[0])) {
      return rest.trimStart();
    }
  }
  return s;
}

function stripRustExtern(input: string): string {
  const s = input.trimStart();
  const rest = stripKeyword(s, 'extern');
  if (rest === null) return s;
  if (rest.startsWith('"')) {
    const close = rest.indexOf('"', 1);
    if (close >= 0) return rest.slice(close + 1).trimStart();
  }
  return rest;
}

const CONTROL_KEYWORDS = new Set([
  'if', 'else', 'for', 'foreach', 'while', 'do', 'switch', 'case', 'catch', 'try', 'finally',
  'return', 'throw', 'new', 'delete', 'typeof', 'sizeof', 'lock', 'using', 'match', 'loop',
  'yield', 'await', 'with',
]);

function isControlKeyword(name: string): boolean {
  return CONTROL_KEYWORDS.has(name);
}

function joinQual(parent: string | null, name: string): string {
  return parent ? `${parent}.${name}` : name;
}

function makeSymbol(
  lines: string[],
  startIdx: number,
  endIdx: number,
  lineOffset: number,
  kind: SemanticSymbolKind,
  name: string,
  parentQual: string | null,
  lang: SemanticLanguage,
  children: SemanticSymbol[],
): SemanticSymbol {
  const qualifiedName = parentQual ? `${parentQual}.${name}` : name;
  const signature = cleanSignature(lines[startIdx]);
  const [bodyHash, rawHash] = computeHashes(lines, startIdx, endIdx, name, lang, kind);
  return {
    id: '',
    kind,
    name,
    qualifiedName,
    signature,
    startLine: startIdx + 1 + lineOffset,
    endLine: endIdx + 1 + lineOffset,
    bodyHash,
    rawHash,
    children,
  };
}

function extractJsTsSymbols(
  lines: string[],
  lang: SemanticLanguage,
  lineOffset: number,
  parentQual: string | null,
): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, lang);
  return extractJsTsRange(
    lines,
    scanned,
    lang,
    0,
    Math.max(0, lines.length - 1),
    0,
    lineOffset,
    parentQual,
    false,
  );
}

function extractJsTsRange(
  lines: string[],
  scanned: ScannedFile,
  lang: SemanticLanguage,
  startLine: number,
  endLine: number,
  targetDepth: number,
  lineOffset: number,
  parentQual: string | null,
  insideClass: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  const modifiers = [
    'export', 'default', 'declare', 'abstract', 'async', 'public', 'private',
    'protected', 'static', 'readonly', 'override', 'const',
  ];

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('}') || code.startsWith('@')) {
      i++;
      continue;
    }
    const stripped = stripLeadingKeywords(code, modifiers);

    const classRest = stripKeyword(stripped, 'class');
    if (classRest !== null) {
      const name = firstIdentIn(classRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const [openL, closeL] = block;
          const qual = joinQual(parentQual, name);
          const children =
            closeL > openL + 1
              ? extractJsTsRange(
                  lines,
                  scanned,
                  lang,
                  openL + 1,
                  closeL - 1,
                  targetDepth + 1,
                  lineOffset,
                  qual,
                  true,
                )
              : [];
          out.push(makeSymbol(lines, i, closeL, lineOffset, 'class', name, parentQual, lang, children));
          i = closeL + 1;
          continue;
        }
      }
    }

    const ifaceRest = stripKeyword(stripped, 'interface');
    if (ifaceRest !== null) {
      const name = firstIdentIn(ifaceRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], lineOffset, 'interface', name, parentQual, lang, []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    const enumRest = stripKeyword(stripped, 'enum');
    if (enumRest !== null) {
      const name = firstIdentIn(enumRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], lineOffset, 'enum', name, parentQual, lang, []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    const fnRest = stripKeyword(stripped, 'function');
    if (fnRest !== null) {
      const cleanRest = fnRest.trimStart().replace(/^\*+/, '').trimStart();
      const name = firstIdentIn(cleanRest) ?? 'default';
      const block = findBraceBlockEnd(scanned, i, endLine);
      if (block) {
        out.push(
          makeSymbol(
            lines,
            i,
            block[1],
            lineOffset,
            insideClass ? 'method' : 'function',
            name,
            parentQual,
            lang,
            [],
          ),
        );
        i = block[1] + 1;
        continue;
      }
    }

    if (!insideClass) {
      const typeRest = stripKeyword(stripped, 'type');
      if (typeRest !== null) {
        const name = firstIdentIn(typeRest);
        if (name && code.includes('=')) {
          const block = findBraceBlockEnd(scanned, i, endLine);
          const closeL = block ? block[1] : findStatementEnd(scanned, i, endLine);
          out.push(makeSymbol(lines, i, closeL, lineOffset, 'statement', name, parentQual, lang, []));
          i = closeL + 1;
          continue;
        }
      }

      const declStripped = stripLeadingKeywords(code, ['export', 'default']);
      const afterVar =
        stripKeyword(declStripped, 'const') ??
        stripKeyword(declStripped, 'let') ??
        stripKeyword(declStripped, 'var');
      if (afterVar !== null) {
        const name = firstIdentIn(afterVar);
        if (name) {
          const lookaheadEnd = Math.min(i + 3, endLine);
          const headerWindow = scanned.codeLines.slice(i, lookaheadEnd + 1).join(' ');
          const isFnExpr =
            headerWindow.includes('=>') ||
            headerWindow.includes('= function') ||
            headerWindow.includes('= async function');
          if (isFnExpr) {
            const arrowIdx = headerWindow.indexOf('=>');
            const wantsBraceBody =
              arrowIdx >= 0 ? headerWindow.slice(arrowIdx + 2).trimStart().startsWith('{') : true;
            const block = wantsBraceBody ? findBraceBlockEnd(scanned, i, endLine) : null;
            const closeL = block ? block[1] : findStatementEnd(scanned, i, endLine);
            out.push(makeSymbol(lines, i, closeL, lineOffset, 'function', name, parentQual, lang, []));
            i = closeL + 1;
            continue;
          }
        }
      }
    } else {
      const memberStripped = stripLeadingKeywords(code, [
        'public', 'private', 'protected', 'static', 'async', 'override', 'readonly', 'abstract',
        'get', 'set',
      ]).replace(/^\*+/, '').trimStart();
      const name = extractMethodNameBeforeParen(memberStripped);
      if (name && !isControlKeyword(name)) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], lineOffset, 'method', name, parentQual, lang, []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    i++;
  }
  return out;
}

function extractMethodNameBeforeParen(s: string): string | null {
  const paren = s.indexOf('(');
  if (paren <= 0) return null;
  const before = s.slice(0, paren).trim();
  const beforeGen = before.split('<')[0].trim();
  if (!beforeGen || beforeGen.includes('=') || beforeGen.includes(' ')) return null;
  const name = beforeGen.replace(/^#+/, '');
  if (name.length > 0 && Array.from(name).every(isWordChar)) {
    return beforeGen;
  }
  return null;
}

function extractRustSymbols(
  lines: string[],
  lineOffset: number,
  parentQual: string | null,
): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'rust');
  return extractRustRange(
    lines,
    scanned,
    0,
    Math.max(0, lines.length - 1),
    0,
    lineOffset,
    parentQual,
    false,
  );
}

function extractRustRange(
  lines: string[],
  scanned: ScannedFile,
  startLine: number,
  endLine: number,
  targetDepth: number,
  lineOffset: number,
  parentQual: string | null,
  insideContainer: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('#') || code.startsWith('}')) {
      i++;
      continue;
    }
    let s = stripRustVisibility(code);
    s = stripLeadingKeywords(s, ['default', 'async', 'unsafe', 'const']);
    s = stripRustExtern(s);

    const fnRest = stripKeyword(s, 'fn');
    if (fnRest !== null) {
      const name = firstIdentIn(fnRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        const closeL = block ? block[1] : findStatementEnd(scanned, i, endLine);
        out.push(
          makeSymbol(
            lines,
            i,
            closeL,
            lineOffset,
            insideContainer ? 'method' : 'function',
            name,
            parentQual,
            'rust',
            [],
          ),
        );
        i = closeL + 1;
        continue;
      }
    }

    const structRest = stripKeyword(s, 'struct');
    if (structRest !== null) {
      const name = firstIdentIn(structRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        const closeL = block ? block[1] : findStatementEnd(scanned, i, endLine);
        out.push(makeSymbol(lines, i, closeL, lineOffset, 'struct', name, parentQual, 'rust', []));
        i = closeL + 1;
        continue;
      }
    }

    const enumRest = stripKeyword(s, 'enum');
    if (enumRest !== null) {
      const name = firstIdentIn(enumRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], lineOffset, 'enum', name, parentQual, 'rust', []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    const traitRest = stripKeyword(s, 'trait');
    if (traitRest !== null) {
      const name = firstIdentIn(traitRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const [openL, closeL] = block;
          const qual = joinQual(parentQual, name);
          const children =
            closeL > openL + 1
              ? extractRustRange(
                  lines,
                  scanned,
                  openL + 1,
                  closeL - 1,
                  targetDepth + 1,
                  lineOffset,
                  qual,
                  true,
                )
              : [];
          out.push(makeSymbol(lines, i, closeL, lineOffset, 'trait', name, parentQual, 'rust', children));
          i = closeL + 1;
          continue;
        }
      }
    }

    const implRest = stripKeyword(s, 'impl');
    if (implRest !== null) {
      const block = findBraceBlockEnd(scanned, i, endLine);
      if (block) {
        const [openL, closeL] = block;
        const name = parseRustImplTarget(implRest);
        const qual = joinQual(parentQual, name);
        const children =
          closeL > openL + 1
            ? extractRustRange(
                lines,
                scanned,
                openL + 1,
                closeL - 1,
                targetDepth + 1,
                lineOffset,
                qual,
                true,
              )
            : [];
        out.push(makeSymbol(lines, i, closeL, lineOffset, 'impl', name, parentQual, 'rust', children));
        i = closeL + 1;
        continue;
      }
    }

    const modRest = stripKeyword(s, 'mod');
    if (modRest !== null) {
      const name = firstIdentIn(modRest);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const [openL, closeL] = block;
          const qual = joinQual(parentQual, name);
          const children =
            closeL > openL + 1
              ? extractRustRange(
                  lines,
                  scanned,
                  openL + 1,
                  closeL - 1,
                  targetDepth + 1,
                  lineOffset,
                  qual,
                  false,
                )
              : [];
          out.push(makeSymbol(lines, i, closeL, lineOffset, 'section', name, parentQual, 'rust', children));
          i = closeL + 1;
          continue;
        }
      }
    }

    if (!insideContainer) {
      const afterVis = stripRustVisibility(code);
      const itemRest =
        stripKeyword(afterVis, 'const') ??
        stripKeyword(afterVis, 'static') ??
        stripKeyword(afterVis, 'type');
      if (itemRest !== null) {
        const name = firstIdentIn(itemRest);
        if (name) {
          const closeL = findStatementEnd(scanned, i, endLine);
          out.push(makeSymbol(lines, i, closeL, lineOffset, 'statement', name, parentQual, 'rust', []));
          i = closeL + 1;
          continue;
        }
      }
    }

    i++;
  }
  return out;
}

function parseRustImplTarget(rest: string): string {
  let s = rest.trim();
  if (s.startsWith('<')) {
    let angle = 0;
    for (let idx = 0; idx < s.length; idx++) {
      if (s[idx] === '<') angle++;
      else if (s[idx] === '>') {
        angle = Math.max(0, angle - 1);
        if (angle === 0) {
          s = s.slice(idx + 1).trim();
          break;
        }
      }
    }
  }
  const beforeBrace = s.split('{')[0];
  const beforeWhere = beforeBrace.split(' where ')[0];
  const cleaned = cleanSignature(beforeWhere);
  return cleaned || 'impl';
}

function lineTogglesTriple(line: string, quote: '"' | "'"): boolean {
  const needle = quote === '"' ? '"""' : "'''";
  let count = 0;
  let pos = line.indexOf(needle);
  while (pos >= 0) {
    count++;
    pos = line.indexOf(needle, pos + 3);
  }
  return count % 2 === 1;
}

function startsUnclosedTriple(trimmed: string): '"' | "'" | null {
  for (const q of ['"', "'"] as const) {
    if (lineTogglesTriple(trimmed, q)) return q;
  }
  return null;
}

function extractPythonSymbols(
  lines: string[],
  startLine: number,
  endExcl: number,
  minIndent: number,
  parentQual: string | null,
  insideClass: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  let inTriple: '"' | "'" | null = null;
  let i = startLine;

  while (i < endExcl) {
    const line = lines[i];
    if (inTriple) {
      if (lineTogglesTriple(line, inTriple)) inTriple = null;
      i++;
      continue;
    }
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) {
      i++;
      continue;
    }
    const openedTriple = startsUnclosedTriple(trimmed);
    if (openedTriple) {
      inTriple = openedTriple;
      i++;
      continue;
    }
    const indent = measureIndent(line);
    if (indent < minIndent) {
      i++;
      continue;
    }

    const classRest = stripKeyword(trimmed, 'class');
    const asyncRest = stripKeyword(trimmed, 'async');
    const defRest =
      (asyncRest !== null ? stripKeyword(asyncRest, 'def') : null) ??
      stripKeyword(trimmed, 'def');

    if (classRest !== null || defRest !== null) {
      const isClass = classRest !== null;
      const name = isClass
        ? (firstIdentIn(classRest) ?? 'AnonymousClass')
        : (firstIdentIn(defRest!) ?? 'anonymous');
      const blockEnd = findPythonBlockEnd(lines, i, endExcl, indent);
      const kind: SemanticSymbolKind = isClass ? 'class' : insideClass ? 'method' : 'function';
      const children =
        isClass && blockEnd > i
          ? extractPythonSymbols(lines, i + 1, blockEnd + 1, indent + 1, joinQual(parentQual, name), true)
          : [];
      out.push(makeSymbol(lines, i, blockEnd, 0, kind, name, parentQual, 'python', children));
      i = blockEnd + 1;
      continue;
    }

    i++;
  }
  return out;
}

function findPythonBlockEnd(
  lines: string[],
  headerLine: number,
  endExcl: number,
  headerIndent: number,
): number {
  let j = headerLine;
  let inTriple: '"' | "'" | null = null;
  let parenDepth = 0;
  while (j < endExcl) {
    const code = stripCommentsPreserveLines(lines[j], 'python');
    for (let c = 0; c < code.length; c++) {
      const ch = code[c];
      if (ch === '(' || ch === '[' || ch === '{') parenDepth++;
      else if (ch === ')' || ch === ']' || ch === '}') parenDepth = Math.max(0, parenDepth - 1);
    }
    if (parenDepth === 0 && code.trimEnd().endsWith(':')) break;
    j++;
  }
  const bodyStart = Math.min(j + 1, endExcl);
  let lastContent = Math.min(j, Math.max(0, endExcl - 1));
  let k = bodyStart;

  while (k < endExcl) {
    const line = lines[k];
    if (inTriple) {
      lastContent = k;
      if (lineTogglesTriple(line, inTriple)) inTriple = null;
      k++;
      continue;
    }
    const trimmed = line.trim();
    if (!trimmed) {
      k++;
      continue;
    }
    const indent = measureIndent(line);
    if (indent <= headerIndent && !trimmed.startsWith('#')) break;
    if (indent > headerIndent) {
      lastContent = k;
      const opened = startsUnclosedTriple(trimmed);
      if (opened) inTriple = opened;
    }
    k++;
  }

  return lastContent;
}

function extractGoSymbols(lines: string[]): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'go');
  const out: SemanticSymbol[] = [];
  const endLine = Math.max(0, lines.length - 1);
  let i = 0;

  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== 0) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code) {
      i++;
      continue;
    }

    const funcRest = stripKeyword(code, 'func');
    if (funcRest !== null) {
      let kind: SemanticSymbolKind = 'function';
      let name: string | null = null;
      let parentQual: string | null = null;

      if (funcRest.startsWith('(')) {
        const closeIdx = funcRest.indexOf(')');
        if (closeIdx > 0) {
          const recv = funcRest.slice(1, closeIdx).trim();
          const recvParts = recv.split(/\s+/);
          const recvType = (recvParts[recvParts.length - 1] || '')
            .replace(/^\*+/, '')
            .split('[')[0];
          name = firstIdentIn(funcRest.slice(closeIdx + 1)) ?? 'method';
          kind = 'method';
          parentQual = recvType || null;
        }
      } else {
        name = firstIdentIn(funcRest);
      }

      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], 0, kind, name, parentQual, 'go', []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    const typeRest = stripKeyword(code, 'type');
    if (typeRest !== null) {
      const name = firstIdentIn(typeRest);
      if (name) {
        const afterName = (typeRest.startsWith(name) ? typeRest.slice(name.length) : typeRest).trimStart();
        const afterGen = afterName.startsWith('[')
          ? afterName.slice(afterName.indexOf(']') + 1).trimStart()
          : afterName;
        if (stripKeyword(afterGen, 'struct') !== null) {
          const block = findBraceBlockEnd(scanned, i, endLine);
          if (block) {
            out.push(makeSymbol(lines, i, block[1], 0, 'struct', name, null, 'go', []));
            i = block[1] + 1;
            continue;
          }
        } else if (stripKeyword(afterGen, 'interface') !== null) {
          const block = findBraceBlockEnd(scanned, i, endLine);
          if (block) {
            out.push(makeSymbol(lines, i, block[1], 0, 'interface', name, null, 'go', []));
            i = block[1] + 1;
            continue;
          }
        } else {
          out.push(makeSymbol(lines, i, i, 0, 'statement', name, null, 'go', []));
          i++;
          continue;
        }
      }
    }

    i++;
  }
  return out;
}

function stripTrailingAngleGroup(s: string): string {
  const trimmed = s.trimEnd();
  if (!trimmed.endsWith('>')) return trimmed;
  let depth = 0;
  for (let idx = trimmed.length - 1; idx >= 0; idx--) {
    if (trimmed[idx] === '>') depth++;
    else if (trimmed[idx] === '<') {
      depth = Math.max(0, depth - 1);
      if (depth === 0) return trimmed.slice(0, idx).trimEnd();
    }
  }
  return trimmed;
}

function extractCFamilyCallableName(s: string): string | null {
  const paren = s.indexOf('(');
  if (paren <= 0) return null;
  const before = s.slice(0, paren).trim();
  if (!before || before.includes('=') || before.includes(';')) return null;
  const beforeGen = stripTrailingAngleGroup(before);
  const parts = beforeGen.split(/[\s*&]+/).filter(Boolean);
  if (parts.length === 0) return null;
  const candidate = parts[parts.length - 1];
  const clean = candidate.replace(/^~+/, '');
  if (!clean) return null;
  if (Array.from(candidate).every((c) => isWordChar(c) || c === ':' || c === '~')) {
    return candidate;
  }
  return null;
}

function extractJavaCSharpSymbols(lines: string[], lang: SemanticLanguage): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, lang);
  return extractJavaCSharpRange(lines, scanned, lang, 0, Math.max(0, lines.length - 1), 0, null, false);
}

function extractJavaCSharpRange(
  lines: string[],
  scanned: ScannedFile,
  lang: SemanticLanguage,
  startLine: number,
  endLine: number,
  targetDepth: number,
  parentQual: string | null,
  insideType: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  const modifiers = [
    'public', 'private', 'protected', 'internal', 'static', 'final', 'abstract', 'sealed',
    'partial', 'virtual', 'override', 'async', 'synchronized', 'extern', 'unsafe', 'readonly',
    'new', 'strictfp', 'native',
  ];

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('@') || code.startsWith('[') || code.startsWith('}')) {
      i++;
      continue;
    }
    const stripped = stripLeadingKeywords(code, modifiers);

    const nsRest = stripKeyword(stripped, 'namespace');
    if (nsRest !== null) {
      const name = nsRest.split(/[{;]/)[0].trim();
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const [openL, closeL] = block;
          const qual = joinQual(parentQual, name);
          const children =
            closeL > openL + 1
              ? extractJavaCSharpRange(lines, scanned, lang, openL + 1, closeL - 1, targetDepth + 1, qual, false)
              : [];
          out.push(makeSymbol(lines, i, closeL, 0, 'section', name, parentQual, lang, children));
          i = closeL + 1;
          continue;
        }
      }
    }

    const typeEntries: Array<[SemanticSymbolKind, string]> = [
      ['class', 'class'],
      ['class', 'record'],
      ['struct', 'struct'],
      ['interface', 'interface'],
      ['enum', 'enum'],
    ];
    let matchedType = false;
    for (const [kind, kw] of typeEntries) {
      const rest = stripKeyword(stripped, kw);
      if (rest !== null) {
        const name = firstIdentIn(rest);
        if (name) {
          const block = findBraceBlockEnd(scanned, i, endLine);
          if (block) {
            const [openL, closeL] = block;
            const qual = joinQual(parentQual, name);
            const children =
              kind !== 'enum' && closeL > openL + 1
                ? extractJavaCSharpRange(lines, scanned, lang, openL + 1, closeL - 1, targetDepth + 1, qual, true)
                : [];
            out.push(makeSymbol(lines, i, closeL, 0, kind, name, parentQual, lang, children));
            i = closeL + 1;
            matchedType = true;
            break;
          }
        }
      }
    }
    if (matchedType) continue;

    if (insideType) {
      const name = extractCFamilyCallableName(stripped);
      if (name && !isControlKeyword(name)) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], 0, 'method', name, parentQual, lang, []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    i++;
  }
  return out;
}

function extractCppSymbols(lines: string[]): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'cpp');
  return extractCppRange(lines, scanned, 0, Math.max(0, lines.length - 1), 0, null, false);
}

function extractCppRange(
  lines: string[],
  scanned: ScannedFile,
  startLine: number,
  endLine: number,
  targetDepth: number,
  parentQual: string | null,
  insideType: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('#') || code.startsWith('}') || code.endsWith(':')) {
      i++;
      continue;
    }
    const stripped = stripLeadingKeywords(code, [
      'inline', 'static', 'virtual', 'explicit', 'constexpr', 'consteval', 'extern', 'friend', 'typename',
    ]);

    const nsRest = stripKeyword(stripped, 'namespace');
    if (nsRest !== null) {
      const name = firstIdentIn(nsRest) ?? 'anonymous';
      const block = findBraceBlockEnd(scanned, i, endLine);
      if (block) {
        const [openL, closeL] = block;
        const qual = joinQual(parentQual, name);
        const children =
          closeL > openL + 1
            ? extractCppRange(lines, scanned, openL + 1, closeL - 1, targetDepth + 1, qual, false)
            : [];
        out.push(makeSymbol(lines, i, closeL, 0, 'section', name, parentQual, 'cpp', children));
        i = closeL + 1;
        continue;
      }
    }

    const clsRest = stripKeyword(stripped, 'class');
    const stRest = stripKeyword(stripped, 'struct');
    if (clsRest !== null || stRest !== null) {
      const kind: SemanticSymbolKind = clsRest !== null ? 'class' : 'struct';
      const name = firstIdentIn((clsRest ?? stRest)!);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const [openL, closeL] = block;
          const qual = joinQual(parentQual, name);
          const children =
            closeL > openL + 1
              ? extractCppRange(lines, scanned, openL + 1, closeL - 1, targetDepth + 1, qual, true)
              : [];
          out.push(makeSymbol(lines, i, closeL, 0, kind, name, parentQual, 'cpp', children));
          i = closeL + 1;
          continue;
        }
      }
    }

    const enumRest = stripKeyword(stripped, 'enum');
    if (enumRest !== null) {
      const inner = stripKeyword(enumRest, 'class') ?? enumRest;
      const name = firstIdentIn(inner);
      if (name) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          out.push(makeSymbol(lines, i, block[1], 0, 'enum', name, parentQual, 'cpp', []));
          i = block[1] + 1;
          continue;
        }
      }
    }

    const rawName = extractCFamilyCallableName(stripped);
    if (rawName) {
      const shortParts = rawName.split('::');
      const short = shortParts[shortParts.length - 1] || rawName;
      if (!isControlKeyword(short)) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          const isMethod = insideType || rawName.includes('::');
          out.push(
            makeSymbol(
              lines,
              i,
              block[1],
              0,
              isMethod ? 'method' : 'function',
              rawName,
              parentQual,
              'cpp',
              [],
            ),
          );
          i = block[1] + 1;
          continue;
        }
      }
    }

    i++;
  }
  return out;
}

function countTagOpens(lowerLine: string, openNeedle: string): number {
  let count = 0;
  let rest = lowerLine;
  let pos = rest.indexOf(openNeedle);
  while (pos >= 0) {
    const after = rest.slice(pos + openNeedle.length);
    const next = after[0];
    if (!next || isWhitespaceChar(next) || next === '>' || next === '/') {
      count++;
    }
    rest = after;
    pos = rest.indexOf(openNeedle);
  }
  return count;
}

function countSubstring(haystack: string, needle: string): number {
  let count = 0;
  let pos = haystack.indexOf(needle);
  while (pos >= 0) {
    count++;
    pos = haystack.indexOf(needle, pos + needle.length);
  }
  return count;
}

function formatHtmlTagName(trimmed: string, tag: string): string {
  const idIdx = trimmed.indexOf('id="');
  if (idIdx >= 0) {
    const rest = trimmed.slice(idIdx + 4);
    const endQ = rest.indexOf('"');
    if (endQ > 0) {
      return `${tag}#${rest.slice(0, endQ)}`;
    }
  }
  if (tag === 'script' && trimmed.includes('setup')) return 'script[setup]';
  if (tag === 'style' && trimmed.includes('scoped')) return 'style[scoped]';
  return tag;
}

function extractVueHtmlSymbols(lines: string[], lang: SemanticLanguage): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  const total = lines.length;
  const trackedTags =
    lang === 'vue'
      ? new Set(['template', 'script', 'style'])
      : new Set([
          'head', 'body', 'header', 'nav', 'main', 'section', 'article', 'aside',
          'footer', 'form', 'script', 'style',
        ]);

  let i = 0;
  while (i < total) {
    const trimmed = lines[i].trim();
    if (
      !trimmed.startsWith('<') ||
      trimmed.startsWith('</') ||
      trimmed.startsWith('<!') ||
      trimmed.startsWith('<?')
    ) {
      i++;
      continue;
    }
    const afterLt = trimmed.slice(1);
    const match = afterLt.match(/^([^\s>/]+)/);
    const tag = match ? match[1].toLowerCase() : '';
    if (!trackedTags.has(tag)) {
      i++;
      continue;
    }

    const openNeedle = `<${tag}`;
    const closeNeedle = `</${tag}>`;
    let depth = 0;
    let endIdx = i;
    let foundClose = false;

    for (let j = i; j < total; j++) {
      const lower = lines[j].toLowerCase();
      const opens = countTagOpens(lower, openNeedle);
      const closes = countSubstring(lower, closeNeedle);
      depth += opens - closes;
      if (depth <= 0 && closes > 0) {
        endIdx = j;
        foundClose = true;
        break;
      }
    }
    if (!foundClose) endIdx = i;

    const label = formatHtmlTagName(trimmed, tag);
    let children: SemanticSymbol[] = [];
    if (endIdx > i + 1) {
      const inner = lines.slice(i + 1, endIdx);
      if (tag === 'script') {
        const scriptLang: SemanticLanguage = trimmed.toLowerCase().includes('ts')
          ? 'typescript'
          : 'javascript';
        children = extractJsTsSymbols(inner, scriptLang, i + 1, label);
      } else if (tag === 'style') {
        children = extractCssSymbols(inner, i + 1, label);
      }
    }

    out.push(makeSymbol(lines, i, endIdx, 0, 'section', label, null, lang, children));
    i = endIdx + 1;
  }
  return out;
}

function extractCssSymbols(
  lines: string[],
  lineOffset: number,
  parentQual: string | null,
): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'css');
  return extractCssRange(
    lines,
    scanned,
    0,
    Math.max(0, lines.length - 1),
    0,
    lineOffset,
    parentQual,
  );
}

function extractCssRange(
  lines: string[],
  scanned: ScannedFile,
  startLine: number,
  endLine: number,
  targetDepth: number,
  lineOffset: number,
  parentQual: string | null,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('}')) {
      i++;
      continue;
    }
    const block = findBraceBlockEnd(scanned, i, endLine);
    if (block) {
      const [openL, closeL] = block;
      const headerParts: string[] = [];
      for (let l = i; l <= openL; l++) {
        const part = l === openL ? scanned.codeLines[l].split('{')[0] : scanned.codeLines[l];
        const t = part.trim();
        if (t) headerParts.push(t);
      }
      const selector = cleanSignature(headerParts.join(' '));
      if (selector) {
        const isNestedAt =
          selector.startsWith('@media') ||
          selector.startsWith('@supports') ||
          selector.startsWith('@layer') ||
          selector.startsWith('@container');
        const children =
          isNestedAt && closeL > openL + 1
            ? extractCssRange(
                lines,
                scanned,
                openL + 1,
                closeL - 1,
                targetDepth + 1,
                lineOffset,
                joinQual(parentQual, selector),
              )
            : [];
        out.push(makeSymbol(lines, i, closeL, lineOffset, 'rule', selector, parentQual, 'css', children));
        i = closeL + 1;
        continue;
      }
    }
    i++;
  }
  return out;
}

function extractJsonSymbols(lines: string[]): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'json');
  return extractJsonObjectKeys(lines, scanned, 0, Math.max(0, lines.length - 1), 1, null, true);
}

function extractJsonKeyName(trimmed: string): string | null {
  if (!trimmed.startsWith('"')) return null;
  const chars = Array.from(trimmed);
  let i = 1;
  let key = '';
  while (i < chars.length) {
    const ch = chars[i];
    if (ch === '\\' && i + 1 < chars.length) {
      key += chars[i + 1];
      i += 2;
    } else if (ch === '"') {
      const rest = chars.slice(i + 1).join('');
      return rest.trimStart().startsWith(':') ? key : null;
    } else {
      key += ch;
      i++;
    }
  }
  return null;
}

function findBracketBlockEnd(codeLines: string[], startLine: number, endLine: number): number {
  let depth = 0;
  let opened = false;
  for (let idx = startLine; idx <= endLine; idx++) {
    const code = codeLines[idx];
    for (let c = 0; c < code.length; c++) {
      if (code[c] === '[') {
        depth++;
        opened = true;
      } else if (code[c] === ']') {
        depth--;
        if (opened && depth === 0) return idx;
      }
    }
  }
  return startLine;
}

function extractJsonObjectKeys(
  lines: string[],
  scanned: ScannedFile,
  startLine: number,
  endLine: number,
  targetDepth: number,
  parentQual: string | null,
  recurse: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  if (startLine > endLine || startLine >= lines.length) return out;

  let i = startLine;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== targetDepth) {
      i++;
      continue;
    }
    const trimmed = lines[i].trim();
    const key = extractJsonKeyName(trimmed);
    if (key !== null) {
      const colonIdx = trimmed.indexOf(':');
      const afterColon = colonIdx >= 0 ? trimmed.slice(colonIdx + 1).trim() : '';
      let closeL = i;
      let isObject = false;
      if (afterColon.startsWith('{')) {
        const block = findBraceBlockEnd(scanned, i, endLine);
        if (block) {
          closeL = block[1];
          isObject = true;
        }
      } else if (afterColon.startsWith('[')) {
        closeL = findBracketBlockEnd(scanned.codeLines, i, endLine);
      }

      const children =
        recurse && isObject && closeL > i + 1
          ? extractJsonObjectKeys(
              lines,
              scanned,
              i + 1,
              closeL - 1,
              targetDepth + 1,
              joinQual(parentQual, key),
              false,
            )
          : [];

      out.push(makeSymbol(lines, i, closeL, 0, 'section', key, parentQual, 'json', children));
      i = closeL + 1;
      continue;
    }
    i++;
  }
  return out;
}

function extractYamlKey(trimmed: string): string | null {
  if (trimmed.startsWith('-')) return null;
  const colon = trimmed.indexOf(':');
  if (colon <= 0) return null;
  const after = trimmed.slice(colon + 1);
  if (after.length > 0 && after[0] !== ' ' && after[0] !== '\t') return null;
  const rawKey = trimmed.slice(0, colon).trim().replace(/^["']|["']$/g, '');
  return rawKey || null;
}

function findFirstChildIndent(
  lines: string[],
  startLine: number,
  endExcl: number,
  parentIndent: number,
): number | null {
  for (let i = startLine; i < endExcl; i++) {
    const t = lines[i].trim();
    if (!t || t.startsWith('#') || t.startsWith('-')) continue;
    const ind = measureIndent(lines[i]);
    if (ind > parentIndent && extractYamlKey(t) !== null) return ind;
  }
  return null;
}

function extractYamlSymbols(lines: string[]): SemanticSymbol[] {
  return extractYamlLevel(lines, 0, lines.length, 0, null, true);
}

function extractYamlLevel(
  lines: string[],
  startLine: number,
  endExcl: number,
  expectedIndent: number,
  parentQual: string | null,
  recurse: boolean,
): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  let i = startLine;
  while (i < endExcl) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith('#') || trimmed === '---' || trimmed === '...') {
      i++;
      continue;
    }
    const indent = measureIndent(lines[i]);
    if (indent !== expectedIndent) {
      i++;
      continue;
    }
    const key = extractYamlKey(trimmed);
    if (key !== null) {
      let endIdx = i;
      let j = i + 1;
      while (j < endExcl) {
        const t = lines[j].trim();
        if (!t) {
          j++;
          continue;
        }
        const ind = measureIndent(lines[j]);
        if (ind <= expectedIndent && !t.startsWith('#')) break;
        if (ind > expectedIndent) endIdx = j;
        j++;
      }

      let children: SemanticSymbol[] = [];
      if (recurse && endIdx > i) {
        const childIndent = findFirstChildIndent(lines, i + 1, endIdx + 1, expectedIndent);
        if (childIndent !== null) {
          children = extractYamlLevel(
            lines,
            i + 1,
            endIdx + 1,
            childIndent,
            joinQual(parentQual, key),
            false,
          );
        }
      }

      out.push(makeSymbol(lines, i, endIdx, 0, 'section', key, parentQual, 'yaml', children));
      i = endIdx + 1;
      continue;
    }
    i++;
  }
  return out;
}

function extractTomlSymbols(lines: string[]): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  const total = lines.length;
  let i = 0;

  while (i < total) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith('#')) {
      i++;
      continue;
    }
    if (trimmed.startsWith('[')) {
      const name = trimmed.replace(/^\[+/, '').split(']')[0].trim();
      let endIdx = i;
      let j = i + 1;
      while (j < total) {
        const t = lines[j].trim();
        if (t.startsWith('[')) break;
        if (t && !t.startsWith('#')) endIdx = j;
        j++;
      }
      if (name) {
        out.push(makeSymbol(lines, i, endIdx, 0, 'section', name, null, 'toml', []));
      }
      i = endIdx + 1;
      continue;
    }
    const eqIdx = trimmed.indexOf('=');
    if (eqIdx > 0) {
      const key = trimmed.slice(0, eqIdx).trim().replace(/^["']|["']$/g, '');
      if (key) {
        out.push(makeSymbol(lines, i, i, 0, 'statement', key, null, 'toml', []));
      }
    }
    i++;
  }
  return out;
}

function extractSqlSymbols(lines: string[]): SemanticSymbol[] {
  const out: SemanticSymbol[] = [];
  const stripped = stripCommentsPreserveLines(lines.join('\n'), 'sql');
  const strippedLines = splitLines(stripped);

  let stmtStart: number | null = null;
  let lastNonEmpty = 0;
  let beginDepth = 0;

  for (let lineIdx = 0; lineIdx < strippedLines.length; lineIdx++) {
    const trimmed = strippedLines[lineIdx].trim();
    if (!trimmed) continue;
    if (stmtStart === null) stmtStart = lineIdx;
    lastNonEmpty = lineIdx;

    const upperWords = lexCanonicalTokens(trimmed, 'sql').map((t) => t.toUpperCase());
    for (const w of upperWords) {
      if (w === 'BEGIN') beginDepth++;
      else if (w === 'END' && beginDepth > 0) beginDepth--;
    }

    if (beginDepth === 0 && trimmed.endsWith(';')) {
      const startIdx = stmtStart;
      stmtStart = null;
      const stmtStripped = strippedLines.slice(startIdx, lineIdx + 1).join(' ');
      const [kind, name] = classifySqlStatement(stmtStripped);
      out.push(makeSymbol(lines, startIdx, lineIdx, 0, kind, name, null, 'sql', []));
    }
  }

  if (stmtStart !== null) {
    const stmtStripped = strippedLines.slice(stmtStart, lastNonEmpty + 1).join(' ');
    const [kind, name] = classifySqlStatement(stmtStripped);
    out.push(makeSymbol(lines, stmtStart, lastNonEmpty, 0, kind, name, null, 'sql', []));
  }

  return out;
}

function classifySqlStatement(strippedStmt: string): [SemanticSymbolKind, string] {
  const words = lexCanonicalTokens(strippedStmt, 'sql').filter((t) =>
    Array.from(t).some(isWordChar),
  );
  if (words.length === 0) return ['statement', 'statement'];
  const upper = words.map((w) => w.toUpperCase());

  if (upper[0] === 'CREATE') {
    let idx = 1;
    const skips = new Set(['OR', 'REPLACE', 'TEMP', 'TEMPORARY', 'UNIQUE', 'MATERIALIZED']);
    while (idx < upper.length && skips.has(upper[idx])) idx++;
    if (idx < upper.length) {
      const objKind = upper[idx];
      let symKind: SemanticSymbolKind = 'statement';
      if (objKind === 'TABLE') symKind = 'struct';
      else if (objKind === 'VIEW') symKind = 'section';
      else if (objKind === 'FUNCTION' || objKind === 'PROCEDURE' || objKind === 'TRIGGER') {
        symKind = 'function';
      }
      idx++;
      if (idx + 2 < upper.length && upper[idx] === 'IF' && upper[idx + 1] === 'NOT' && upper[idx + 2] === 'EXISTS') {
        idx += 3;
      }
      return [symKind, words[idx] ?? objKind];
    }
  }

  if (upper[0] === 'ALTER' && words.length >= 3) {
    return ['statement', `ALTER ${upper[1]} ${words[2]}`];
  }

  if (upper[0] === 'SELECT') {
    const fromPos = upper.indexOf('FROM');
    if (fromPos >= 0 && words[fromPos + 1]) {
      return ['statement', `SELECT ${words[fromPos + 1]}`];
    }
  }

  if (upper[0] === 'INSERT' && words.length >= 3 && upper[1] === 'INTO') {
    return ['statement', `INSERT INTO ${words[2]}`];
  }

  if ((upper[0] === 'UPDATE' || upper[0] === 'DELETE') && words.length >= 2) {
    const target = upper[1] === 'FROM' ? (words[2] ?? '') : words[1];
    if (target) return ['statement', `${upper[0]} ${target}`];
  }

  return ['statement', words.length >= 2 ? `${upper[0]} ${words[1]}` : upper[0]];
}

function extractGenericSymbols(lines: string[]): SemanticSymbol[] {
  const scanned = scanBraceFile(lines, 'generic');
  const out: SemanticSymbol[] = [];
  const endLine = Math.max(0, lines.length - 1);
  let i = 0;
  while (i <= endLine) {
    if (scanned.lineStartDepths[i] !== 0) {
      i++;
      continue;
    }
    const code = scanned.codeLines[i].trim();
    if (!code || code.startsWith('}')) {
      i++;
      continue;
    }
    const block = findBraceBlockEnd(scanned, i, endLine);
    if (block) {
      const name = firstIdentIn(code) ?? `block_${i + 1}`;
      out.push(makeSymbol(lines, i, block[1], 0, 'section', name, null, 'generic', []));
      i = block[1] + 1;
      continue;
    }
    i++;
  }
  return out;
}

function assignSymbolIds(symbols: SemanticSymbol[], prefix: string): void {
  const seen = new Map<string, number>();
  for (const sym of symbols) {
    const key = `${sym.kind}:${sym.name}`;
    const ordinal = seen.get(key) ?? 0;
    seen.set(key, ordinal + 1);
    const id = prefix ? `${prefix}/${key}#${ordinal}` : `${key}#${ordinal}`;
    sym.id = id;
    if (sym.children.length > 0) {
      assignSymbolIds(sym.children, id);
    }
  }
}

type PairMatchOrigin = 'exactName' | 'renamedBody';

function diffSymbolLists(
  left: readonly SemanticSymbol[],
  right: readonly SemanticSymbol[],
  depth: number,
): SemanticDiffEntry[] {
  const matchedLeft: Array<number | null> = new Array(left.length).fill(null);
  const matchedRight: Array<number | null> = new Array(right.length).fill(null);
  const leftOrigin: Array<PairMatchOrigin | null> = new Array(left.length).fill(null);

  const leftBuckets = new Map<string, number[]>();
  const rightBuckets = new Map<string, number[]>();

  for (let li = 0; li < left.length; li++) {
    const key = `${left[li].kind}\x00${left[li].name}`;
    const arr = leftBuckets.get(key);
    if (arr) arr.push(li);
    else leftBuckets.set(key, [li]);
  }
  for (let ri = 0; ri < right.length; ri++) {
    const key = `${right[ri].kind}\x00${right[ri].name}`;
    const arr = rightBuckets.get(key);
    if (arr) arr.push(ri);
    else rightBuckets.set(key, [ri]);
  }

  const visitedKeys = new Set<string>();
  for (const sym of left) {
    const key = `${sym.kind}\x00${sym.name}`;
    if (visitedKeys.has(key)) continue;
    visitedKeys.add(key);
    const lIndices = leftBuckets.get(key);
    const rIndices = rightBuckets.get(key);
    if (!lIndices || !rIndices) continue;

    const usedR = new Set<number>();
    for (const li of lIndices) {
      const ri = rIndices.find((r) => !usedR.has(r) && right[r].rawHash === left[li].rawHash);
      if (ri !== undefined) {
        matchedLeft[li] = ri;
        matchedRight[ri] = li;
        leftOrigin[li] = 'exactName';
        usedR.add(ri);
      }
    }
    for (const li of lIndices) {
      if (matchedLeft[li] !== null) continue;
      const ri = rIndices.find((r) => !usedR.has(r) && right[r].bodyHash === left[li].bodyHash);
      if (ri !== undefined) {
        matchedLeft[li] = ri;
        matchedRight[ri] = li;
        leftOrigin[li] = 'exactName';
        usedR.add(ri);
      }
    }
    for (const li of lIndices) {
      if (matchedLeft[li] !== null) continue;
      const ri = rIndices.find((r) => !usedR.has(r));
      if (ri !== undefined) {
        matchedLeft[li] = ri;
        matchedRight[ri] = li;
        leftOrigin[li] = 'exactName';
        usedR.add(ri);
      }
    }
  }

  const rightByHash = new Map<string, number[]>();
  for (let ri = 0; ri < right.length; ri++) {
    if (matchedRight[ri] === null) {
      const key = `${right[ri].kind}\x00${right[ri].bodyHash}`;
      const arr = rightByHash.get(key);
      if (arr) arr.push(ri);
      else rightByHash.set(key, [ri]);
    }
  }
  for (let li = 0; li < left.length; li++) {
    if (matchedLeft[li] !== null) continue;
    const key = `${left[li].kind}\x00${left[li].bodyHash}`;
    const candidates = rightByHash.get(key);
    if (!candidates) continue;
    const ri = candidates.find((r) => matchedRight[r] === null);
    if (ri !== undefined) {
      matchedLeft[li] = ri;
      matchedRight[ri] = li;
      leftOrigin[li] = 'renamedBody';
    }
  }

  const exactPairs: Array<[number, number]> = [];
  for (let li = 0; li < left.length; li++) {
    const ri = matchedLeft[li];
    if (ri !== null && leftOrigin[li] === 'exactName') {
      exactPairs.push([li, ri]);
    }
  }
  const lisIndices = longestIncreasingSubsequenceIndices(exactPairs);
  const movedLeftSet = new Set<number>();
  for (let pairIdx = 0; pairIdx < exactPairs.length; pairIdx++) {
    if (!lisIndices.has(pairIdx)) {
      movedLeftSet.add(exactPairs[pairIdx][0]);
    }
  }

  const entries: SemanticDiffEntry[] = [];
  const emittedLeft: boolean[] = new Array(left.length).fill(false);
  let nextUnmatchedLeft = 0;

  for (let ri = 0; ri < right.length; ri++) {
    const rSym = right[ri];
    const li = matchedRight[ri];
    if (li !== null) {
      while (nextUnmatchedLeft < li) {
        if (!emittedLeft[nextUnmatchedLeft] && matchedLeft[nextUnmatchedLeft] === null) {
          entries.push(makeDeletedEntry(left[nextUnmatchedLeft], depth));
          emittedLeft[nextUnmatchedLeft] = true;
        }
        nextUnmatchedLeft++;
      }
      emittedLeft[li] = true;

      const lSym = left[li];
      const origin = leftOrigin[li] ?? 'exactName';
      let change: SemanticChangeKind;
      if (origin === 'renamedBody') {
        change = 'renamed';
      } else {
        const isMoved = movedLeftSet.has(li);
        const sameBody = lSym.bodyHash === rSym.bodyHash;
        const sameRaw = lSym.rawHash === rSym.rawHash;
        if (isMoved) {
          change = sameBody ? 'moved' : 'movedAndModified';
        } else if (sameRaw) {
          change = 'unchanged';
        } else if (sameBody) {
          change = 'cosmeticOnly';
        } else {
          change = 'modified';
        }
      }

      const children =
        lSym.children.length > 0 || rSym.children.length > 0
          ? diffSymbolLists(lSym.children, rSym.children, depth + 1)
          : [];

      entries.push({
        id: rSym.id,
        kind: rSym.kind,
        name: rSym.name,
        leftName: lSym.name,
        rightName: rSym.name,
        qualifiedName: rSym.qualifiedName,
        signature: rSym.signature,
        change,
        leftRange: { startLine: lSym.startLine, endLine: lSym.endLine },
        rightRange: { startLine: rSym.startLine, endLine: rSym.endLine },
        leftBodyHash: lSym.bodyHash,
        rightBodyHash: rSym.bodyHash,
        depth,
        children,
      });
    } else {
      entries.push(makeAddedEntry(rSym, depth));
    }
  }

  for (let li = 0; li < left.length; li++) {
    if (!emittedLeft[li] && matchedLeft[li] === null) {
      entries.push(makeDeletedEntry(left[li], depth));
    }
  }

  return entries;
}

function makeAddedEntry(sym: SemanticSymbol, depth: number): SemanticDiffEntry {
  return {
    id: sym.id,
    kind: sym.kind,
    name: sym.name,
    leftName: null,
    rightName: sym.name,
    qualifiedName: sym.qualifiedName,
    signature: sym.signature,
    change: 'added',
    leftRange: null,
    rightRange: { startLine: sym.startLine, endLine: sym.endLine },
    leftBodyHash: null,
    rightBodyHash: sym.bodyHash,
    depth,
    children: sym.children.map((c) => makeAddedEntry(c, depth + 1)),
  };
}

function makeDeletedEntry(sym: SemanticSymbol, depth: number): SemanticDiffEntry {
  return {
    id: sym.id,
    kind: sym.kind,
    name: sym.name,
    leftName: sym.name,
    rightName: null,
    qualifiedName: sym.qualifiedName,
    signature: sym.signature,
    change: 'deleted',
    leftRange: { startLine: sym.startLine, endLine: sym.endLine },
    rightRange: null,
    leftBodyHash: sym.bodyHash,
    rightBodyHash: null,
    depth,
    children: sym.children.map((c) => makeDeletedEntry(c, depth + 1)),
  };
}

function longestIncreasingSubsequenceIndices(pairs: readonly [number, number][]): Set<number> {
  const n = pairs.length;
  if (n === 0) return new Set();
  const tails: number[] = [];
  const prev: Array<number | null> = new Array(n).fill(null);

  for (let i = 0; i < n; i++) {
    const val = pairs[i][1];
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = lo + ((hi - lo) >> 1);
      if (pairs[tails[mid]][1] < val) lo = mid + 1;
      else hi = mid;
    }
    if (lo > 0) prev[i] = tails[lo - 1];
    if (lo === tails.length) tails.push(i);
    else tails[lo] = i;
  }

  const result = new Set<number>();
  let cur: number | null = tails.length > 0 ? tails[tails.length - 1] : null;
  while (cur !== null) {
    result.add(cur);
    cur = prev[cur];
  }
  return result;
}

function flattenEntries(entries: readonly SemanticDiffEntry[], out: SemanticDiffEntry[]): void {
  for (const entry of entries) {
    out.push({ ...entry, children: [] });
    if (entry.children.length > 0) {
      flattenEntries(entry.children, out);
    }
  }
}

function summarizeEntries(flat: readonly SemanticDiffEntry[]): SemanticDiffSummary {
  const summary: SemanticDiffSummary = {
    totalSymbols: flat.length,
    unchanged: 0,
    cosmeticOnly: 0,
    modified: 0,
    moved: 0,
    movedAndModified: 0,
    renamed: 0,
    added: 0,
    deleted: 0,
    meaningfulChanges: 0,
  };
  for (const entry of flat) {
    switch (entry.change) {
      case 'unchanged':
        summary.unchanged++;
        break;
      case 'cosmeticOnly':
        summary.cosmeticOnly++;
        break;
      case 'modified':
        summary.modified++;
        break;
      case 'moved':
        summary.moved++;
        break;
      case 'movedAndModified':
        summary.movedAndModified++;
        break;
      case 'renamed':
        summary.renamed++;
        break;
      case 'added':
        summary.added++;
        break;
      case 'deleted':
        summary.deleted++;
        break;
    }
  }
  summary.meaningfulChanges =
    summary.modified +
    summary.moved +
    summary.movedAndModified +
    summary.renamed +
    summary.added +
    summary.deleted;
  return summary;
}
