export function formatBytes(bytes?: number | null): string {
  if (bytes == null) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatTime(ms?: number | null): string {
  if (!ms) return '';
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function basename(path: string): string {
  if (!path) return '';
  const clean = path.replace(/[\\/]+$/, '');
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean;
}

const EXT_LANGUAGE_MAP: Record<string, string> = {
  rs: 'rust',
  ets: 'arkts',
  ts: 'typescript',
  mts: 'typescript',
  cts: 'typescript',
  tsx: 'tsx',
  js: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  jsx: 'jsx',
  vue: 'vue',
  svelte: 'svelte',
  html: 'html',
  htm: 'html',
  xml: 'xml',
  svg: 'xml',
  plist: 'xml',
  csproj: 'xml',
  xaml: 'xml',
  css: 'css',
  scss: 'scss',
  less: 'less',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  yml: 'yaml',
  yaml: 'yaml',
  toml: 'toml',
  ini: 'ini',
  conf: 'ini',
  cfg: 'ini',
  env: 'ini',
  properties: 'ini',
  py: 'python',
  pyw: 'python',
  java: 'java',
  kt: 'kotlin',
  kts: 'kotlin',
  swift: 'swift',
  dart: 'dart',
  php: 'php',
  phtml: 'php',
  php5: 'php',
  php8: 'php',
  rb: 'ruby',
  rake: 'ruby',
  gemspec: 'ruby',
  ru: 'ruby',
  lua: 'lua',
  tf: 'hcl',
  tfvars: 'hcl',
  hcl: 'hcl',
  proto: 'protobuf',
  dockerfile: 'dockerfile',
  graphql: 'graphql',
  gql: 'graphql',
  cs: 'csharp',
  go: 'go',
  c: 'cpp',
  cpp: 'cpp',
  cc: 'cpp',
  cxx: 'cpp',
  h: 'cpp',
  hpp: 'cpp',
  hh: 'cpp',
  sql: 'sql',
  md: 'markdown',
  markdown: 'markdown',
  sh: 'shell',
  bash: 'shell',
  zsh: 'shell',
  ps1: 'powershell',
  psm1: 'powershell',
  bat: 'batch',
  cmd: 'batch',
};

export function detectLanguage(path: string): string {
  const base = basename(path);
  if (!base) return 'plaintext';
  const lower = base.toLowerCase();
  if (lower === '.env' || lower.startsWith('.env.')) return 'ini';
  if (
    lower === 'dockerfile' ||
    lower.startsWith('dockerfile.') ||
    lower.endsWith('.dockerfile') ||
    lower === 'containerfile' ||
    lower.startsWith('containerfile.')
  ) {
    return 'dockerfile';
  }
  if (
    lower === 'gemfile' ||
    lower === 'rakefile' ||
    lower === 'podfile' ||
    lower === 'vagrantfile'
  ) {
    return 'ruby';
  }
  const dot = lower.lastIndexOf('.');
  if (dot <= 0) return 'plaintext';
  const ext = lower.slice(dot + 1);
  return EXT_LANGUAGE_MAP[ext] || 'plaintext';
}

export function countLines(text: string): number {
  if (!text) return 0;
  let count = 1;
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) === 10) count++;
  }
  return count;
}

export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

const TS_KEYWORDS = [
  'export', 'import', 'from', 'as', 'default', 'interface', 'type', 'enum', 'namespace',
  'const', 'let', 'var', 'function', 'async', 'await', 'return', 'yield',
  'if', 'else', 'for', 'of', 'in', 'while', 'do', 'switch', 'case', 'break', 'continue',
  'new', 'class', 'extends', 'implements', 'super', 'this', 'constructor',
  'throw', 'try', 'catch', 'finally', 'typeof', 'instanceof', 'keyof', 'readonly',
  'public', 'private', 'protected', 'static', 'abstract', 'override', 'declare', 'satisfies',
  'true', 'false', 'null', 'undefined', 'void', 'never', 'unknown', 'any',
];

const KEYWORD_SETS: Record<string, Set<string>> = {
  rust: new Set([
    'fn', 'let', 'mut', 'pub', 'struct', 'enum', 'impl', 'trait', 'match', 'if', 'else',
    'for', 'in', 'while', 'loop', 'break', 'continue', 'return', 'use', 'mod', 'as', 'async',
    'await', 'const', 'static', 'where', 'type', 'crate', 'super', 'self', 'Self', 'ref',
    'move', 'unsafe', 'extern', 'dyn', 'Ok', 'Err', 'Some', 'None', 'true', 'false',
  ]),
  typescript: new Set(TS_KEYWORDS),
  arkts: new Set([
    ...TS_KEYWORDS,
    'struct', 'build', 'aboutToAppear', 'aboutToDisappear', 'onPageShow', 'onPageHide',
    'onBackPress', 'ForEach', 'LazyForEach', 'Resource',
  ]),
  javascript: new Set([
    'export', 'import', 'from', 'as', 'default', 'const', 'let', 'var', 'function',
    'async', 'await', 'return', 'yield', 'if', 'else', 'for', 'of', 'in', 'while', 'do',
    'switch', 'case', 'break', 'continue', 'new', 'class', 'extends', 'super', 'this',
    'throw', 'try', 'catch', 'finally', 'typeof', 'instanceof', 'static', 'true', 'false',
    'null', 'undefined', 'void',
  ]),
  python: new Set([
    'def', 'class', 'import', 'from', 'as', 'return', 'if', 'elif', 'else', 'for', 'while',
    'break', 'continue', 'in', 'is', 'not', 'and', 'or', 'try', 'except', 'finally', 'with',
    'yield', 'async', 'await', 'lambda', 'global', 'nonlocal', 'assert', 'del', 'match',
    'case', 'True', 'False', 'None', 'pass', 'raise', 'self',
  ]),
  java: new Set([
    'public', 'private', 'protected', 'class', 'interface', 'enum', 'record', 'extends',
    'implements', 'static', 'final', 'abstract', 'synchronized', 'volatile', 'transient',
    'void', 'return', 'if', 'else', 'for', 'while', 'do', 'switch', 'case', 'default',
    'break', 'continue', 'new', 'this', 'super', 'try', 'catch', 'finally', 'throw',
    'throws', 'import', 'package', 'instanceof', 'var', 'true', 'false', 'null',
  ]),
  csharp: new Set([
    'public', 'private', 'protected', 'internal', 'class', 'struct', 'record', 'interface',
    'enum', 'namespace', 'using', 'static', 'readonly', 'const', 'virtual', 'override',
    'abstract', 'sealed', 'partial', 'async', 'await', 'var', 'void', 'return', 'yield',
    'if', 'else', 'for', 'foreach', 'in', 'while', 'do', 'switch', 'case', 'default',
    'break', 'continue', 'new', 'this', 'base', 'try', 'catch', 'finally', 'throw',
    'is', 'as', 'ref', 'out', 'params', 'get', 'set', 'init', 'where', 'select', 'from',
    'true', 'false', 'null', 'string', 'int', 'long', 'bool', 'double', 'decimal', 'object',
  ]),
  kotlin: new Set([
    'package', 'import', 'fun', 'val', 'var', 'class', 'interface', 'object', 'data',
    'sealed', 'enum', 'open', 'abstract', 'override', 'private', 'protected', 'public',
    'internal', 'companion', 'suspend', 'inline', 'lateinit', 'const', 'typealias',
    'return', 'if', 'else', 'when', 'for', 'in', 'while', 'do', 'break', 'continue',
    'try', 'catch', 'finally', 'throw', 'is', 'as', 'this', 'super', 'by', 'where',
    'true', 'false', 'null', 'Unit', 'Any', 'Nothing',
  ]),
  swift: new Set([
    'import', 'func', 'let', 'var', 'class', 'struct', 'enum', 'protocol', 'extension',
    'actor', 'typealias', 'associatedtype', 'init', 'deinit', 'subscript', 'static',
    'public', 'private', 'fileprivate', 'internal', 'open', 'final', 'override', 'mutating',
    'nonmutating', 'convenience', 'required', 'weak', 'unowned', 'lazy', 'inout',
    'async', 'await', 'throws', 'rethrows', 'try', 'catch', 'throw', 'defer', 'guard',
    'if', 'else', 'switch', 'case', 'default', 'for', 'in', 'while', 'repeat', 'break',
    'continue', 'fallthrough', 'return', 'where', 'self', 'Self', 'super', 'is', 'as',
    'some', 'any', 'true', 'false', 'nil',
  ]),
  dart: new Set([
    'abstract', 'as', 'assert', 'async', 'await', 'base', 'break', 'case', 'catch',
    'class', 'const', 'continue', 'covariant', 'default', 'deferred', 'do', 'dynamic',
    'else', 'enum', 'export', 'extends', 'extension', 'external', 'factory', 'false',
    'final', 'finally', 'for', 'Function', 'get', 'hide', 'if', 'implements', 'import',
    'in', 'interface', 'is', 'late', 'library', 'mixin', 'new', 'null', 'on', 'operator',
    'part', 'required', 'rethrow', 'return', 'sealed', 'set', 'show', 'static', 'super',
    'switch', 'sync', 'this', 'throw', 'true', 'try', 'typedef', 'var', 'void', 'when',
    'while', 'with', 'yield',
  ]),
  php: new Set([
    'abstract', 'and', 'array', 'as', 'break', 'callable', 'case', 'catch', 'class',
    'clone', 'const', 'continue', 'declare', 'default', 'do', 'echo', 'else', 'elseif',
    'empty', 'enddeclare', 'endfor', 'endforeach', 'endif', 'endswitch', 'endwhile',
    'enum', 'eval', 'exit', 'extends', 'final', 'finally', 'fn', 'for', 'foreach',
    'function', 'global', 'goto', 'if', 'implements', 'include', 'include_once',
    'instanceof', 'insteadof', 'interface', 'isset', 'list', 'match', 'namespace', 'new',
    'or', 'print', 'private', 'protected', 'public', 'readonly', 'require', 'require_once',
    'return', 'static', 'switch', 'throw', 'trait', 'try', 'unset', 'use', 'var',
    'while', 'xor', 'yield', 'true', 'false', 'null', 'self', 'parent',
  ]),
  ruby: new Set([
    'alias', 'and', 'begin', 'break', 'case', 'class', 'def', 'do', 'else', 'elsif',
    'end', 'ensure', 'false', 'for', 'if', 'in', 'module', 'next', 'nil', 'not', 'or',
    'redo', 'rescue', 'retry', 'return', 'self', 'super', 'then', 'true', 'undef',
    'unless', 'until', 'when', 'while', 'yield', 'require', 'require_relative', 'include',
    'extend', 'prepend', 'attr_reader', 'attr_writer', 'attr_accessor', 'private',
    'protected', 'public', 'raise', 'lambda', 'proc',
  ]),
  lua: new Set([
    'and', 'break', 'do', 'else', 'elseif', 'end', 'false', 'for', 'function', 'goto',
    'if', 'in', 'local', 'nil', 'not', 'or', 'repeat', 'return', 'then', 'true', 'until',
    'while',
  ]),
  hcl: new Set([
    'resource', 'data', 'variable', 'output', 'locals', 'module', 'provider', 'terraform',
    'required_providers', 'required_version', 'backend', 'lifecycle', 'dynamic', 'content',
    'for_each', 'count', 'depends_on', 'provisioner', 'connection', 'moved', 'import',
    'check', 'assert', 'for', 'in', 'if', 'true', 'false', 'null', 'string', 'number',
    'bool', 'list', 'map', 'set', 'object', 'tuple', 'any',
  ]),
  protobuf: new Set([
    'syntax', 'edition', 'package', 'import', 'public', 'weak', 'option', 'message',
    'enum', 'service', 'rpc', 'returns', 'stream', 'oneof', 'map', 'repeated', 'optional',
    'required', 'reserved', 'extensions', 'extend', 'to', 'max', 'group', 'true', 'false',
    'double', 'float', 'int32', 'int64', 'uint32', 'uint64', 'sint32', 'sint64', 'fixed32',
    'fixed64', 'sfixed32', 'sfixed64', 'bool', 'string', 'bytes',
  ]),
  dockerfile: new Set([
    'FROM', 'AS', 'RUN', 'CMD', 'LABEL', 'MAINTAINER', 'EXPOSE', 'ENV', 'ADD', 'COPY',
    'ENTRYPOINT', 'VOLUME', 'USER', 'WORKDIR', 'ARG', 'ONBUILD', 'STOPSIGNAL',
    'HEALTHCHECK', 'SHELL', 'NONE',
  ]),
  graphql: new Set([
    'query', 'mutation', 'subscription', 'fragment', 'on', 'type', 'interface', 'union',
    'enum', 'input', 'scalar', 'extend', 'implements', 'directive', 'schema', 'repeatable',
    'true', 'false', 'null', 'ID', 'String', 'Int', 'Float', 'Boolean',
  ]),
  go: new Set([
    'func', 'package', 'import', 'type', 'struct', 'interface', 'var', 'const', 'if', 'else',
    'for', 'range', 'break', 'continue', 'return', 'go', 'defer', 'select', 'case', 'default',
    'switch', 'chan', 'map', 'fallthrough', 'goto', 'true', 'false', 'nil', 'iota',
  ]),
  cpp: new Set([
    'int', 'long', 'short', 'unsigned', 'signed', 'float', 'double', 'char', 'void', 'bool',
    'size_t', 'auto', 'const', 'constexpr', 'static', 'extern', 'inline', 'struct', 'class',
    'enum', 'union', 'namespace', 'using', 'typedef', 'template', 'typename', 'return',
    'if', 'else', 'for', 'while', 'do', 'switch', 'case', 'default', 'break', 'continue',
    'new', 'delete', 'try', 'catch', 'throw', 'public', 'private', 'protected', 'virtual',
    'override', 'final', 'noexcept', 'explicit', 'nullptr', 'this', 'true', 'false', 'include',
  ]),
  sql: new Set([
    'SELECT', 'FROM', 'WHERE', 'JOIN', 'LEFT', 'RIGHT', 'INNER', 'OUTER', 'FULL', 'CROSS',
    'ON', 'GROUP', 'BY', 'HAVING', 'ORDER', 'ASC', 'DESC', 'LIMIT', 'OFFSET', 'INSERT',
    'INTO', 'VALUES', 'UPDATE', 'SET', 'DELETE', 'CREATE', 'TABLE', 'INDEX', 'VIEW', 'ALTER',
    'DROP', 'AS', 'AND', 'OR', 'NOT', 'IN', 'IS', 'NULL', 'LIKE', 'BETWEEN', 'EXISTS',
    'CASE', 'WHEN', 'THEN', 'ELSE', 'END', 'UNION', 'ALL', 'DISTINCT', 'COUNT', 'SUM',
    'AVG', 'MIN', 'MAX', 'PRIMARY', 'KEY', 'FOREIGN', 'REFERENCES', 'DEFAULT', 'BEGIN',
    'COMMIT', 'ROLLBACK', 'TRUE', 'FALSE',
  ]),
  shell: new Set([
    'if', 'then', 'else', 'elif', 'fi', 'for', 'in', 'do', 'done', 'while', 'until',
    'case', 'esac', 'function', 'return', 'export', 'local', 'readonly', 'declare', 'unset',
    'set', 'shift', 'exit', 'echo', 'printf', 'cd', 'pwd', 'source', 'exec', 'eval',
    'trap', 'true', 'false',
  ]),
  powershell: new Set([
    'function', 'filter', 'param', 'begin', 'process', 'end', 'if', 'elseif', 'else',
    'switch', 'for', 'foreach', 'in', 'while', 'do', 'until', 'break', 'continue', 'return',
    'try', 'catch', 'finally', 'throw', 'class', 'enum', 'using', 'exit', 'true', 'false',
    'null',
  ]),
  batch: new Set([
    'ECHO', 'SET', 'SETLOCAL', 'ENDLOCAL', 'IF', 'ELSE', 'EXIST', 'DEFINED', 'NOT', 'EQU',
    'NEQ', 'LSS', 'LEQ', 'GTR', 'GEQ', 'FOR', 'IN', 'DO', 'GOTO', 'CALL', 'EXIT', 'PAUSE',
    'REM', 'OFF', 'ON', 'SHIFT', 'START', 'CD', 'DIR', 'COPY', 'DEL', 'MKDIR', 'RMDIR',
  ]),
};

/** Splits an escaped HTML line into `[codePart, commentPart]` at the first unquoted comment delimiter. */
function splitEscapedInlineComment(
  esc: string,
  markers: string[],
  requireLeadingSpace = true,
): [string, string] {
  let inDouble = false;
  let inSingle = false;
  for (let i = 0; i < esc.length; i++) {
    if (esc.startsWith('&quot;', i) && !inSingle) {
      inDouble = !inDouble;
      i += 5;
      continue;
    }
    if (esc.startsWith('&#39;', i) && !inDouble) {
      inSingle = !inSingle;
      i += 4;
      continue;
    }
    if (inDouble || inSingle) continue;
    for (const marker of markers) {
      if (esc.startsWith(marker, i)) {
        if (!requireLeadingSpace || i === 0 || /\s/.test(esc[i - 1])) {
          return [esc.slice(0, i), esc.slice(i)];
        }
      }
    }
  }
  return [esc, ''];
}

const MARKUP_ATTR_RE =
  /(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|([A-Za-z_:@.#-][\w:@.#-]*)(?=\s*=)/g;

const MAX_HIGHLIGHT_LINE_CHARS = 2000;

function highlightMarkupLine(esc: string, allowSlashComment: boolean): string {
  const trimmed = esc.trimStart();
  if (allowSlashComment && trimmed.startsWith('//')) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  let out = '';
  let pos = 0;
  const len = esc.length;
  while (pos < len) {
    const lt = esc.indexOf('&lt;', pos);
    if (lt < 0) {
      out += esc.slice(pos);
      break;
    }
    if (lt > pos) out += esc.slice(pos, lt);
    // Comment `<!-- ... -->`
    if (esc.startsWith('&lt;!--', lt)) {
      const endComment = esc.indexOf('--&gt;', lt + 7);
      if (endComment < 0) {
        out += `<span class="tok-comment">${esc.slice(lt)}</span>`;
        break;
      }
      out += `<span class="tok-comment">${esc.slice(lt, endComment + 6)}</span>`;
      pos = endComment + 6;
      continue;
    }
    const gt = esc.indexOf('&gt;', lt + 4);
    if (gt < 0) {
      out += esc.slice(lt);
      break;
    }
    const inner = esc.slice(lt + 4, gt);
    const tagMatch = /^(\/?[A-Za-z_?!:][\w.:-]*)([\s\S]*?)$/.exec(inner);
    if (!tagMatch) {
      out += '&lt;';
      pos = lt + 4;
      continue;
    }
    const tagName = tagMatch[1];
    let attrs = tagMatch[2];
    let selfClose = '';
    if (attrs.endsWith('/')) {
      selfClose = '/';
      attrs = attrs.slice(0, -1);
    }
    if (!attrs) {
      out += `<span class="tok-kw">&lt;${tagName}${selfClose}&gt;</span>`;
    } else {
      const hiAttrs = attrs.replace(
        MARKUP_ATTR_RE,
        (am, strTok: string | undefined, entTok: string | undefined, attrTok: string | undefined) => {
          if (strTok) return `<span class="tok-str">${strTok}</span>`;
          if (entTok) return entTok;
          if (attrTok) return `<span class="tok-key">${attrTok}</span>`;
          return am;
        },
      );
      out += `<span class="tok-kw">&lt;${tagName}</span>${hiAttrs}<span class="tok-kw">${selfClose}&gt;</span>`;
    }
    pos = gt + 4;
  }
  return out;
}

const CSS_VALUE_RE =
  /(\/\*[\s\S]*?(?:\*\/|$)|\/\/.*$)|(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|(#[0-9a-fA-F]{3,8}\b)|(!important\b)|(--[\w-]+|\$[\w-]+|@[\w-]+)|((?:^|[\s:(,])(?:-?\d+(?:\.\d+)?(?:px|rem|em|vh|vw|vmin|vmax|%|ms|s|deg|rad|fr|ch|pt)?)\b)/g;

const CSS_SELECTOR_RE =
  /(\/\*[\s\S]*?(?:\*\/|$)|\/\/.*$)|(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|(@[a-zA-Z_-][\w-]*)|(--[\w-]+|\$[\w-]+)|(#[0-9a-fA-F]{3,8}\b)|([.#][a-zA-Z_-][\w-]*|::?[a-zA-Z_-][\w-]*)/g;

function highlightCssLine(esc: string): string {
  const trimmed = esc.trimStart();
  if (trimmed.startsWith('/*') || trimmed.startsWith('*/') || trimmed.startsWith('//') || /^\*(?:\s|$)/.test(trimmed)) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  const prop = /^(\s*)(--[\w-]+|\$[\w-]+|@[\w-]+|[a-zA-Z_-][\w-]*)(\s*:\s*)(.*)$/.exec(esc);
  if (prop && !esc.includes('{') && !prop[2].startsWith('@media') && !prop[2].startsWith('@supports')) {
    const [, indent, name, sep, val] = prop;
    const hiVal = val.replace(
      CSS_VALUE_RE,
      (
        m,
        comment: string | undefined,
        strTok: string | undefined,
        entTok: string | undefined,
        hexTok: string | undefined,
        impTok: string | undefined,
        varTok: string | undefined,
        numTok: string | undefined,
      ) => {
        if (comment) return `<span class="tok-comment">${comment}</span>`;
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (entTok) return entTok;
        if (hexTok) return `<span class="tok-num">${hexTok}</span>`;
        if (impTok) return `<span class="tok-kw">${impTok}</span>`;
        if (varTok) return `<span class="tok-key">${varTok}</span>`;
        if (numTok) {
          const lead = /^[\s:(,]/.test(numTok) ? numTok[0] : '';
          const body = lead ? numTok.slice(1) : numTok;
          return `${lead}<span class="tok-num">${body}</span>`;
        }
        return m;
      },
    );
    return `${indent}<span class="tok-key">${name}</span>${sep}${hiVal}`;
  }
  return esc.replace(
    CSS_SELECTOR_RE,
    (
      m,
      comment: string | undefined,
      strTok: string | undefined,
      entTok: string | undefined,
      atTok: string | undefined,
      varTok: string | undefined,
      hexTok: string | undefined,
      selTok: string | undefined,
    ) => {
      if (comment) return `<span class="tok-comment">${comment}</span>`;
      if (strTok) return `<span class="tok-str">${strTok}</span>`;
      if (entTok) return entTok;
      if (atTok) return `<span class="tok-kw">${atTok}</span>`;
      if (varTok) return `<span class="tok-key">${varTok}</span>`;
      if (hexTok) return `<span class="tok-num">${hexTok}</span>`;
      if (selTok) return `<span class="tok-kw">${selTok}</span>`;
      return m;
    },
  );
}

const CONFIG_VALUE_RE =
  /(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|(!![\w-]+|[&*][A-Za-z_][\w-]*)|\b(true|false|null|yes|no|on|off)\b|\b(0x[0-9a-fA-F]+|\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}:\d{2}(?:Z|[+-]\d{2}:\d{2})?)?|\d+(?:\.\d+)?)\b/gi;

function highlightConfigValue(val: string, yamlMode: boolean): string {
  return val.replace(
    CONFIG_VALUE_RE,
    (
      m,
      strTok: string | undefined,
      entTok: string | undefined,
      tagTok: string | undefined,
      kwTok: string | undefined,
      numTok: string | undefined,
    ) => {
      if (strTok) return `<span class="tok-str">${strTok}</span>`;
      if (entTok) return entTok;
      if (tagTok) return yamlMode ? `<span class="tok-kw">${tagTok}</span>` : m;
      if (kwTok) {
        if (!yamlMode && !/^(?:true|false)$/i.test(kwTok)) return m;
        return `<span class="tok-kw">${kwTok}</span>`;
      }
      if (numTok) return `<span class="tok-num">${numTok}</span>`;
      return m;
    },
  );
}

function highlightYamlLine(esc: string): string {
  const trimmed = esc.trimStart();
  if (trimmed.startsWith('#')) return `<span class="tok-comment">${esc}</span>`;
  if (/^(?:---|\.\.\.)\s*$/.test(trimmed)) return `<span class="tok-kw">${esc}</span>`;
  const [codePart, commentPart] = splitEscapedInlineComment(esc, ['#'], true);
  const commentHtml = commentPart ? `<span class="tok-comment">${commentPart}</span>` : '';
  const kv = /^(\s*(?:-\s+)?)([^:\s][^:]*?)(\s*:)(\s+.*|$)$/.exec(codePart);
  if (kv) {
    const [, prefix, key, colon, rest] = kv;
    const prefixHtml = prefix.includes('-')
      ? prefix.replace('-', '<span class="tok-kw">-</span>')
      : prefix;
    return `${prefixHtml}<span class="tok-key">${key}</span>${colon}${highlightConfigValue(rest, true)}${commentHtml}`;
  }
  const listItem = /^(\s*)(-)(\s+)(.*)$/.exec(codePart);
  if (listItem) {
    const [, indent, dash, sp, rest] = listItem;
    return `${indent}<span class="tok-kw">${dash}</span>${sp}${highlightConfigValue(rest, true)}${commentHtml}`;
  }
  return `${highlightConfigValue(codePart, true)}${commentHtml}`;
}

function highlightTomlIniLine(esc: string, lang: string): string {
  const trimmed = esc.trimStart();
  if (trimmed.startsWith('#') || (lang !== 'toml' && trimmed.startsWith(';'))) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  const markers = lang === 'toml' ? ['#'] : ['#', ';'];
  const [codePart, commentPart] = splitEscapedInlineComment(esc, markers, true);
  const commentHtml = commentPart ? `<span class="tok-comment">${commentPart}</span>` : '';
  if (/^\s*\[.+\]\s*$/.test(codePart)) {
    return `<span class="tok-kw">${codePart}</span>${commentHtml}`;
  }
  const kv = /^(\s*)(export\s+)?([A-Za-z0-9_.\-/]+)(\s*=\s*)(.*)$/.exec(codePart);
  if (kv) {
    const [, indent, exp, key, eq, val] = kv;
    const expHtml = exp ? `<span class="tok-kw">${exp}</span>` : '';
    return `${indent}${expHtml}<span class="tok-key">${key}</span>${eq}${highlightConfigValue(val, false)}${commentHtml}`;
  }
  return `${highlightConfigValue(codePart, false)}${commentHtml}`;
}

const MD_INLINE_RE =
  /(`[^`]+`)|(\[[^\]]+\])(\([^)]+\))|(\*\*[^*]+\*\*|__[^_]+__)|(&#?\w+;)/g;

function highlightMarkdownLine(esc: string): string {
  const trimmed = esc.trimStart();
  if (/^#{1,6}\s/.test(trimmed)) return `<span class="tok-kw">${esc}</span>`;
  if (/^(?:```|~~~)/.test(trimmed)) return `<span class="tok-comment">${esc}</span>`;
  if (trimmed.startsWith('&gt;')) return `<span class="tok-comment">${esc}</span>`;
  if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) return `<span class="tok-comment">${esc}</span>`;

  let prefixHtml = '';
  let body = esc;
  const list = /^(\s*(?:[-*+]|\d+\.)\s+(?:\[[ xX]\]\s+)?)(.*)$/.exec(esc);
  if (list) {
    prefixHtml = `<span class="tok-kw">${list[1]}</span>`;
    body = list[2];
  }
  const hiBody = body.replace(
    MD_INLINE_RE,
    (
      m,
      codeTok: string | undefined,
      linkLabel: string | undefined,
      linkHref: string | undefined,
      boldTok: string | undefined,
      entTok: string | undefined,
    ) => {
      if (codeTok) return `<span class="tok-str">${codeTok}</span>`;
      if (linkLabel && linkHref) {
        return `<span class="tok-key">${linkLabel}</span><span class="tok-str">${linkHref}</span>`;
      }
      if (boldTok) return `<span class="tok-key">${boldTok}</span>`;
      if (entTok) return entTok;
      return m;
    },
  );
  return `${prefixHtml}${hiBody}`;
}

const SHELL_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;|`[^`]*`)|(&#?\w+;)|(\$\{[^}]+\}|\$[A-Za-z_][\w:]*|\$[0-9@*?#!-]|%[A-Za-z0-9_]+%)|\b(\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_-]*)\b/g;

function highlightShellLine(esc: string, kind: 'shell' | 'powershell' | 'batch'): string {
  const trimmed = esc.trimStart();
  if (kind === 'batch') {
    if (/^(?:rem\b|::)/i.test(trimmed)) return `<span class="tok-comment">${esc}</span>`;
  } else if (trimmed.startsWith('#')) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  const [codePart, commentPart] =
    kind === 'batch' ? [esc, ''] : splitEscapedInlineComment(esc, ['#'], true);
  const commentHtml = commentPart ? `<span class="tok-comment">${commentPart}</span>` : '';
  const kwSet = KEYWORD_SETS[kind];
  const ci = kind === 'powershell' || kind === 'batch';
  const hiCode = codePart.replace(
    SHELL_TOKEN_RE,
    (
      m,
      strTok: string | undefined,
      entTok: string | undefined,
      varTok: string | undefined,
      numTok: string | undefined,
      identTok: string | undefined,
    ) => {
      if (strTok) return `<span class="tok-str">${strTok}</span>`;
      if (entTok) return entTok;
      if (varTok) return `<span class="tok-key">${varTok}</span>`;
      if (numTok) return `<span class="tok-num">${numTok}</span>`;
      if (identTok) {
        const lookup = kind === 'batch' ? identTok.toUpperCase() : ci ? identTok.toLowerCase() : identTok;
        if (kwSet.has(lookup)) return `<span class="tok-kw">${identTok}</span>`;
      }
      return m;
    },
  );
  return `${hiCode}${commentHtml}`;
}

// Single-pass escaped-HTML tokenizers: avoid placeholder sentinel collisions and protect strings/entities.
const ESCAPED_CLIKE_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;|`[^`]*`)|(\/\/.*$|\/\*[\s\S]*?(?:\*\/|$))|(&#?\w+;)|(@[A-Za-z_][A-Za-z0-9_]*|#\s*(?:include|define|ifdef|ifndef|endif|pragma|if|else|elif|region|endregion)\b)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_PYTHON_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;)|(#.*$)|(&#?\w+;)|(@[A-Za-z_][A-Za-z0-9_.]*)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_SQL_TOKEN_RE =
  /(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(--.*$)|(&#?\w+;)|\b(\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_JSON_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;)(\s*:)?|(\/\/.*$)|(&#?\w+;)|\b(true|false|null)\b|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g;

const ESCAPED_PHP_TOKEN_RE =
  /(&lt;\?(?:php|=)?|\?&gt;)|(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;)|(\/\/.*$|\/\*[\s\S]*?(?:\*\/|$)|#.*$)|(&#?\w+;)|(\$[A-Za-z_][A-Za-z0-9_]*)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_RUBY_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;)|(#.*$)|(&#?\w+;)|(@@?[A-Za-z_][A-Za-z0-9_]*|\$[A-Za-z_][A-Za-z0-9_]*|:[A-Za-z_][A-Za-z0-9_?!]*)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_LUA_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;)|(--.*$)|(&#?\w+;)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_HCL_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;)|(\/\/.*$|\/\*[\s\S]*?(?:\*\/|$)|#.*$)|(&#?\w+;)|(\$\{[^}]+\})|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_-]*)(?=\s*=)|\b([A-Za-z_][A-Za-z0-9_-]*)\b/g;

const ESCAPED_GRAPHQL_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;)|(#.*$)|(&#?\w+;)|(@[A-Za-z_][A-Za-z0-9_]*|\$[A-Za-z_][A-Za-z0-9_]*)|\b(-?\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_DOCKERFILE_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|(\$\{[^}]+\}|\$[A-Za-z_][A-Za-z0-9_]*|--[A-Za-z0-9_-]+=?)|\b(\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

const ESCAPED_SVELTE_SCRIPT_TOKEN_RE =
  /(&quot;(?:\\.|[^&\\]|&(?!quot;))*?&quot;|&#39;(?:\\.|[^&\\]|&(?!#39;))*?&#39;|`[^`]*`)|(\/\/.*$|\/\*[\s\S]*?(?:\*\/|$))|(&#?\w+;)|(\{[#:/@][a-z]+\b|\$(?:state|derived|effect|props|bindable|inspect|host)\b|@[A-Za-z_][A-Za-z0-9_]*)|\b(0x[0-9a-fA-F]+|\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

function highlightDockerfileLine(esc: string): string {
  const trimmed = esc.trimStart();
  if (trimmed.startsWith('#')) return `<span class="tok-comment">${esc}</span>`;
  const [codePart, commentPart] = splitEscapedInlineComment(esc, ['#'], true);
  const commentHtml = commentPart ? `<span class="tok-comment">${commentPart}</span>` : '';
  const kwSet = KEYWORD_SETS.dockerfile;
  let seenFirstWord = false;
  const hiCode = codePart.replace(
    ESCAPED_DOCKERFILE_TOKEN_RE,
    (
      m,
      strTok: string | undefined,
      entTok: string | undefined,
      varOrFlagTok: string | undefined,
      numTok: string | undefined,
      identTok: string | undefined,
    ) => {
      if (strTok) return `<span class="tok-str">${strTok}</span>`;
      if (entTok) return entTok;
      if (varOrFlagTok) return `<span class="tok-key">${varOrFlagTok}</span>`;
      if (numTok) return `<span class="tok-num">${numTok}</span>`;
      if (identTok) {
        const upper = identTok.toUpperCase();
        const isLeading = !seenFirstWord;
        seenFirstWord = true;
        if ((isLeading || upper === 'AS' || upper === 'NONE') && kwSet.has(upper)) {
          return `<span class="tok-kw">${identTok}</span>`;
        }
      }
      return m;
    },
  );
  return `${hiCode}${commentHtml}`;
}

/**
 * Lightweight, safe single-pass syntax highlighter for diff code lines (runs only on visible virtual rows).
 */
export function highlightCodeLine(text: string, lang: string): string {
  const esc = escapeHtml(text);
  if (!text || lang === 'plaintext' || text.length > MAX_HIGHLIGHT_LINE_CHARS) return esc;

  if (lang === 'html' || lang === 'xml' || lang === 'svg') {
    return highlightMarkupLine(esc, false);
  }
  if (lang === 'vue' || lang === 'svelte') {
    if (/&lt;\/?[A-Za-z_?!:]/.test(esc)) {
      return highlightMarkupLine(esc, true);
    }
    const trimmedSfc = text.trimStart();
    if (trimmedSfc.startsWith('//') || trimmedSfc.startsWith('/*') || trimmedSfc.startsWith('*/')) {
      return `<span class="tok-comment">${esc}</span>`;
    }
    const tsKw = KEYWORD_SETS.typescript;
    if (lang === 'svelte') {
      return esc.replace(
        ESCAPED_SVELTE_SCRIPT_TOKEN_RE,
        (match, strTok, commentTok, entityTok, specialTok, numTok, identTok) => {
          if (strTok) return `<span class="tok-str">${strTok}</span>`;
          if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
          if (entityTok) return entityTok;
          if (specialTok) {
            return specialTok.startsWith('{')
              ? `<span class="tok-kw">${specialTok}</span>`
              : `<span class="tok-key">${specialTok}</span>`;
          }
          if (numTok) return `<span class="tok-num">${numTok}</span>`;
          if (identTok && tsKw.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
          return match;
        },
      );
    }
    return esc.replace(
      ESCAPED_CLIKE_TOKEN_RE,
      (match, strTok, commentTok, entityTok, decoTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (decoTok) return `<span class="tok-key">${decoTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && tsKw.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }
  if (lang === 'dockerfile') {
    return highlightDockerfileLine(esc);
  }
  if (lang === 'css' || lang === 'scss' || lang === 'less') {
    return highlightCssLine(esc);
  }
  if (lang === 'yaml') {
    return highlightYamlLine(esc);
  }
  if (lang === 'toml' || lang === 'ini' || lang === 'conf' || lang === 'env') {
    return highlightTomlIniLine(esc, lang);
  }
  if (lang === 'markdown') {
    return highlightMarkdownLine(esc);
  }
  if (lang === 'shell' || lang === 'powershell' || lang === 'batch') {
    return highlightShellLine(esc, lang);
  }
  if (lang === 'json') {
    const trimmed = text.trimStart();
    if (trimmed.startsWith('//')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_JSON_TOKEN_RE,
      (
        match,
        strTok: string | undefined,
        colonTok: string | undefined,
        commentTok: string | undefined,
        entTok: string | undefined,
        kwTok: string | undefined,
        numTok: string | undefined,
      ) => {
        if (strTok) {
          return colonTok
            ? `<span class="tok-key">${strTok}</span>${colonTok}`
            : `<span class="tok-str">${strTok}</span>`;
        }
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entTok) return entTok;
        if (kwTok) return `<span class="tok-kw">${kwTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        return match;
      },
    );
  }

  const trimmed = text.trimStart();
  const resolvedLang = lang === 'tsx' || lang === 'jsx' ? 'typescript' : lang;
  const kwSet = KEYWORD_SETS[resolvedLang];
  if (!kwSet) return esc;

  if (resolvedLang === 'php') {
    return esc.replace(
      ESCAPED_PHP_TOKEN_RE,
      (match, tagTok, strTok, commentTok, entityTok, varTok, numTok, identTok) => {
        if (tagTok) return `<span class="tok-kw">${tagTok}</span>`;
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (varTok) return `<span class="tok-key">${varTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok.toLowerCase())) {
          return `<span class="tok-kw">${identTok}</span>`;
        }
        return match;
      },
    );
  }

  if (resolvedLang === 'ruby') {
    if (trimmed.startsWith('#')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_RUBY_TOKEN_RE,
      (match, strTok, commentTok, entityTok, symOrVarTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (symOrVarTok) return `<span class="tok-key">${symOrVarTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }

  if (resolvedLang === 'lua') {
    if (trimmed.startsWith('--')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_LUA_TOKEN_RE,
      (match, strTok, commentTok, entityTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }

  if (resolvedLang === 'hcl') {
    if (trimmed.startsWith('#') || trimmed.startsWith('//') || trimmed.startsWith('/*')) {
      return `<span class="tok-comment">${esc}</span>`;
    }
    return esc.replace(
      ESCAPED_HCL_TOKEN_RE,
      (match, strTok, commentTok, entityTok, interpTok, numTok, attrKeyTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (interpTok) return `<span class="tok-key">${interpTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (attrKeyTok) {
          return kwSet.has(attrKeyTok)
            ? `<span class="tok-kw">${attrKeyTok}</span>`
            : `<span class="tok-key">${attrKeyTok}</span>`;
        }
        if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }

  if (resolvedLang === 'graphql') {
    if (trimmed.startsWith('#')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_GRAPHQL_TOKEN_RE,
      (match, strTok, commentTok, entityTok, dirOrVarTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (dirOrVarTok) return `<span class="tok-key">${dirOrVarTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }

  if (resolvedLang === 'python') {
    if (trimmed.startsWith('#')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_PYTHON_TOKEN_RE,
      (match, strTok, commentTok, entityTok, decoTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (decoTok) return `<span class="tok-key">${decoTok}</span>`;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
        return match;
      },
    );
  }

  if (resolvedLang === 'sql') {
    if (trimmed.startsWith('--')) return `<span class="tok-comment">${esc}</span>`;
    return esc.replace(
      ESCAPED_SQL_TOKEN_RE,
      (match, strTok, commentTok, entityTok, numTok, identTok) => {
        if (strTok) return `<span class="tok-str">${strTok}</span>`;
        if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
        if (entityTok) return entityTok;
        if (numTok) return `<span class="tok-num">${numTok}</span>`;
        if (identTok && kwSet.has(identTok.toUpperCase())) {
          return `<span class="tok-kw">${identTok}</span>`;
        }
        return match;
      },
    );
  }

  if (trimmed.startsWith('//') || trimmed.startsWith('/*') || trimmed.startsWith('*/')) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  return esc.replace(
    ESCAPED_CLIKE_TOKEN_RE,
    (match, strTok, commentTok, entityTok, decoTok, numTok, identTok) => {
      if (strTok) return `<span class="tok-str">${strTok}</span>`;
      if (commentTok) return `<span class="tok-comment">${commentTok}</span>`;
      if (entityTok) return entityTok;
      if (decoTok) return `<span class="tok-key">${decoTok}</span>`;
      if (numTok) return `<span class="tok-num">${numTok}</span>`;
      if (identTok && kwSet.has(identTok)) return `<span class="tok-kw">${identTok}</span>`;
      return match;
    },
  );
}
