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

export function detectLanguage(path: string): string {
  const ext = (path.split('.').pop() || '').toLowerCase();
  const map: Record<string, string> = {
    rs: 'rust', ts: 'typescript', tsx: 'tsx', js: 'javascript', jsx: 'jsx',
    vue: 'html', html: 'html', css: 'css', json: 'json', xml: 'xml',
    yml: 'yaml', yaml: 'yaml', toml: 'toml', py: 'python', java: 'java',
    go: 'go', c: 'cpp', cpp: 'cpp', h: 'cpp', sql: 'sql', md: 'markdown',
    sh: 'shell', ini: 'ini',
  };
  return map[ext] || 'plaintext';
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

const KEYWORD_SETS: Record<string, Set<string>> = {
  rust: new Set(['fn','let','mut','pub','struct','enum','impl','trait','match','if','else','for','while','loop','return','use','mod','async','await','const','static','where','type','crate','self','Self','Ok','Err','Some','None','true','false']),
  typescript: new Set(['export','import','from','interface','type','const','let','var','function','async','await','return','if','else','for','while','switch','case','break','new','class','extends','implements','throw','try','catch','finally','public','private','readonly','true','false','null','undefined']),
  javascript: new Set(['export','import','from','const','let','var','function','async','await','return','if','else','for','while','switch','case','break','new','class','extends','throw','try','catch','finally','true','false','null','undefined']),
  python: new Set(['def','class','import','from','as','return','if','elif','else','for','while','in','not','and','or','try','except','finally','with','yield','async','await','True','False','None','pass','raise']),
  java: new Set(['public','private','protected','class','interface','extends','implements','static','final','void','return','if','else','for','while','new','try','catch','throw','import','package','true','false','null']),
  go: new Set(['func','package','import','type','struct','interface','var','const','if','else','for','range','return','go','defer','select','case','switch','chan','map','true','false','nil']),
  cpp: new Set(['int','long','float','double','char','void','bool','auto','const','static','struct','class','namespace','template','typename','return','if','else','for','while','switch','case','include','public','private','virtual','override','nullptr','true','false']),
  sql: new Set(['SELECT','FROM','WHERE','JOIN','LEFT','RIGHT','INNER','ON','GROUP','BY','ORDER','LIMIT','INSERT','INTO','VALUES','UPDATE','SET','DELETE','CREATE','TABLE','ALTER','DROP','AS','AND','OR','NOT','NULL','DISTINCT','COUNT','SUM']),
};

// Single-pass escaped-HTML tokenizer: avoids placeholder sentinel collisions and protects strings from keyword highlighting.
const ESCAPED_CODE_TOKEN_RE =
  /(&quot;(?:[^&]|&(?!quot;))*?&quot;|&#39;(?:[^&]|&(?!#39;))*?&#39;)|(&#?\w+;)|\b(\d+(?:\.\d+)?)\b|\b([A-Za-z_][A-Za-z0-9_]*)\b/g;

/**
 * Lightweight, safe single-pass syntax highlighter for diff code lines (runs only on visible virtual rows).
 */
export function highlightCodeLine(text: string, lang: string): string {
  const esc = escapeHtml(text);
  if (!text || lang === 'plaintext') return esc;
  const trimmed = text.trimStart();
  if (trimmed.startsWith('//') || trimmed.startsWith('#') || trimmed.startsWith('--')) {
    return `<span class="tok-comment">${esc}</span>`;
  }
  if (lang === 'json') {
    return esc
      .replace(/(&quot;(?:[^&]|&(?!quot;))*&quot;)(\s*:)/g, '<span class="tok-key">$1</span>$2')
      .replace(/(:\s*)(&quot;(?:[^&]|&(?!quot;))*&quot;)/g, '$1<span class="tok-str">$2</span>')
      .replace(/\b(true|false|null)\b/g, '<span class="tok-kw">$1</span>')
      .replace(/(:\s*)(-?\d+(?:\.\d+)?)/g, '$1<span class="tok-num">$2</span>');
  }
  const resolvedLang = lang === 'tsx' || lang === 'jsx' ? 'typescript' : lang;
  const kwSet = KEYWORD_SETS[resolvedLang];
  if (!kwSet) return esc;
  const isSql = resolvedLang === 'sql';
  return esc.replace(ESCAPED_CODE_TOKEN_RE, (match, strTok, entityTok, numTok, identTok) => {
    if (strTok) return `<span class="tok-str">${strTok}</span>`;
    if (entityTok) return entityTok;
    if (numTok) return `<span class="tok-num">${numTok}</span>`;
    if (identTok && kwSet.has(isSql ? identTok.toUpperCase() : identTok)) {
      return `<span class="tok-kw">${identTok}</span>`;
    }
    return match;
  });
}
