<script setup lang="ts">
import { computed, ref } from 'vue';
import Icon from '../Icon.vue';
import { tr } from '../../i18n';

const props = defineProps<{
  leftText: string;
  rightText: string;
  leftTitle?: string;
  rightTitle?: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'jump-line', side: 'left' | 'right', lineNo: number): void;
}>();

// ---------- Zero-XSS Safe URL & Pure-AST Markdown Parser ----------

type SimpleInline =
  | { type: 'text'; text: string }
  | { type: 'code'; text: string }
  | { type: 'strong'; text: string }
  | { type: 'em'; text: string }
  | { type: 'strongEm'; text: string }
  | { type: 'del'; text: string };

type InlineNode =
  | SimpleInline
  | { type: 'link'; href: string; children: SimpleInline[] }
  | { type: 'imageAlt'; alt: string };

type TableAlign = 'left' | 'center' | 'right' | null;

interface MdBlockBase {
  index: number;
  startLine: number;
  endLine: number;
  raw: string;
  fingerprint: string;
}

type MdBlock =
  | (MdBlockBase & { kind: 'heading'; level: 1 | 2 | 3 | 4 | 5 | 6; inlines: InlineNode[] })
  | (MdBlockBase & { kind: 'paragraph'; inlines: InlineNode[] })
  | (MdBlockBase & { kind: 'code'; lang: string; code: string })
  | (MdBlockBase & {
      kind: 'list';
      ordered: boolean;
      items: Array<{ inlines: InlineNode[]; checked: boolean | null }>;
    })
  | (MdBlockBase & { kind: 'blockquote'; lines: InlineNode[][] })
  | (MdBlockBase & {
      kind: 'table';
      headers: InlineNode[][];
      aligns: TableAlign[];
      rows: InlineNode[][][];
    })
  | (MdBlockBase & { kind: 'hr' });

type BlockDiffStatus = 'equal' | 'changed' | 'added' | 'removed';

interface AlignedMdSlot {
  key: string;
  status: BlockDiffStatus;
  left: MdBlock | null;
  right: MdBlock | null;
}

function isSafeHttpUrl(raw: string): string | null {
  let candidate = raw.trim();
  if (!candidate) return null;
  if (candidate.startsWith('<') && candidate.endsWith('>')) {
    candidate = candidate.slice(1, -1).trim();
  }
  // Strip optional Markdown link title: https://example.com "Title"
  const titleMatch = /^(\S+)(?:\s+(?:"[^"]*"|'[^']*'|\([^)]*\)))?$/.exec(candidate);
  if (titleMatch) {
    candidate = titleMatch[1];
  }
  if (/[\u0000-\u001f\u007f\s<>"'`]/.test(candidate)) return null;
  if (!/^https?:\/\//i.test(candidate)) return null;
  try {
    const parsed = new URL(candidate);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
    if (!parsed.hostname) return null;
    return parsed.href;
  } catch {
    return null;
  }
}

function pushTextNode<T extends { type: string; text?: string }>(out: T[], ch: string) {
  const prev = out[out.length - 1];
  if (prev && prev.type === 'text' && typeof prev.text === 'string') {
    prev.text += ch;
  } else {
    out.push({ type: 'text', text: ch } as T);
  }
}

function isWordChar(ch: string | undefined): boolean {
  return Boolean(ch && /[A-Za-z0-9_]/.test(ch));
}

function findMatchingDelim(src: string, start: number, delim: string, checkWordBoundary = false): number {
  let i = start;
  while (i <= src.length - delim.length) {
    if (src[i] === '\\') {
      i += 2;
      continue;
    }
    if (src.startsWith(delim, i)) {
      const inner = src.slice(start, i);
      if (inner.length > 0 && !inner.startsWith(' ') && !inner.endsWith(' ')) {
        if (!checkWordBoundary || !isWordChar(src[i + delim.length])) {
          return i;
        }
      }
    }
    i++;
  }
  return -1;
}

function parseSimpleInlines(src: string): SimpleInline[] {
  const out: SimpleInline[] = [];
  let i = 0;
  const n = src.length;

  while (i < n) {
    const ch = src[i];

    // Backslash escape for Markdown punctuation
    if (ch === '\\' && i + 1 < n && /[\\`*_{}[\]()#+\-.!~|>]/.test(src[i + 1])) {
      pushTextNode(out, src[i + 1]);
      i += 2;
      continue;
    }

    // Inline code span (`...` or ``...``)
    if (ch === '`') {
      let ticks = 1;
      while (i + ticks < n && src[i + ticks] === '`') ticks++;
      const delim = '`'.repeat(ticks);
      const close = src.indexOf(delim, i + ticks);
      if (close > i + ticks) {
        let content = src.slice(i + ticks, close);
        if (content.length >= 2 && content.startsWith(' ') && content.endsWith(' ') && content.trim().length > 0) {
          content = content.slice(1, -1);
        }
        out.push({ type: 'code', text: content });
        i = close + ticks;
        continue;
      }
    }

    // Bold + Italic (***text*** or ___text___)
    if (src.startsWith('***', i) || (src.startsWith('___', i) && !isWordChar(src[i - 1]))) {
      const delim = src.slice(i, i + 3);
      const close = findMatchingDelim(src, i + 3, delim, delim === '___');
      if (close > i + 3) {
        out.push({ type: 'strongEm', text: src.slice(i + 3, close) });
        i = close + 3;
        continue;
      }
    }

    // Bold (**text** or __text__)
    if (src.startsWith('**', i) || (src.startsWith('__', i) && !isWordChar(src[i - 1]))) {
      const delim = src.slice(i, i + 2);
      const close = findMatchingDelim(src, i + 2, delim, delim === '__');
      if (close > i + 2) {
        out.push({ type: 'strong', text: src.slice(i + 2, close) });
        i = close + 2;
        continue;
      }
    }

    // Strikethrough (~~text~~)
    if (src.startsWith('~~', i)) {
      const close = findMatchingDelim(src, i + 2, '~~');
      if (close > i + 2) {
        out.push({ type: 'del', text: src.slice(i + 2, close) });
        i = close + 2;
        continue;
      }
    }

    // Italic (*text* or _text_)
    if (ch === '*' || (ch === '_' && !isWordChar(src[i - 1]))) {
      const close = findMatchingDelim(src, i + 1, ch, ch === '_');
      if (close > i + 1) {
        out.push({ type: 'em', text: src.slice(i + 1, close) });
        i = close + 1;
        continue;
      }
    }

    pushTextNode(out, ch);
    i++;
  }

  return out;
}

function findBracketEnd(src: string, openIdx: number): number {
  let depth = 0;
  for (let i = openIdx; i < src.length; i++) {
    if (src[i] === '\\') {
      i++;
      continue;
    }
    if (src[i] === '[') depth++;
    else if (src[i] === ']') {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function findParenEnd(src: string, openIdx: number): number {
  let depth = 0;
  for (let i = openIdx; i < src.length; i++) {
    if (src[i] === '\\') {
      i++;
      continue;
    }
    if (src[i] === '(') depth++;
    else if (src[i] === ')') {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function parseInlines(src: string): InlineNode[] {
  const out: InlineNode[] = [];
  let buf = '';
  let i = 0;
  const n = src.length;

  const flushBuf = () => {
    if (!buf) return;
    out.push(...parseSimpleInlines(buf));
    buf = '';
  };

  while (i < n) {
    // Preserve code spans verbatim so `[a](b)` inside backticks is not parsed as a link
    if (src[i] === '`') {
      let ticks = 1;
      while (i + ticks < n && src[i + ticks] === '`') ticks++;
      const delim = '`'.repeat(ticks);
      const close = src.indexOf(delim, i + ticks);
      if (close > i + ticks) {
        buf += src.slice(i, close + ticks);
        i = close + ticks;
        continue;
      }
    }

    if (src[i] === '\\' && i + 1 < n) {
      buf += src.slice(i, i + 2);
      i += 2;
      continue;
    }

    // Image syntax ![alt](url) -> render strictly as safe text badge (zero <img> / zero XSS)
    if (src[i] === '!' && src[i + 1] === '[') {
      const closeBracket = findBracketEnd(src, i + 1);
      if (closeBracket > i + 1 && src[closeBracket + 1] === '(') {
        const closeParen = findParenEnd(src, closeBracket + 1);
        if (closeParen > closeBracket + 1) {
          flushBuf();
          const alt = src.slice(i + 2, closeBracket).trim();
          out.push({ type: 'imageAlt', alt: alt || tr('图片', 'Image') });
          i = closeParen + 1;
          continue;
        }
      }
    }

    // Link syntax [label](url) -> strictly http(s):// only
    if (src[i] === '[') {
      const closeBracket = findBracketEnd(src, i);
      if (closeBracket > i && src[closeBracket + 1] === '(') {
        const closeParen = findParenEnd(src, closeBracket + 1);
        if (closeParen > closeBracket + 1) {
          const label = src.slice(i + 1, closeBracket);
          const rawUrl = src.slice(closeBracket + 2, closeParen);
          const safeHref = isSafeHttpUrl(rawUrl);
          flushBuf();
          if (safeHref) {
            out.push({
              type: 'link',
              href: safeHref,
              children: parseSimpleInlines(label || safeHref),
            });
          } else {
            // Non-http(s) scheme (e.g. javascript:, data:, vbscript:) rendered strictly as harmless text
            out.push(...parseSimpleInlines(label || rawUrl));
          }
          i = closeParen + 1;
          continue;
        }
      }
    }

    buf += src[i];
    i++;
  }

  flushBuf();
  return out;
}

const FENCE_OPEN_RE = /^\s{0,3}(`{3,}|~{3,})\s*([^\s`~]*).*$/;
const ATX_HEADING_RE = /^\s{0,3}(#{1,6})(?:\s+(.*?))?\s*#*\s*$/;
const HR_RE = /^\s{0,3}(?:(?:\*\s*){3,}|(?:-\s*){3,}|(?:_\s*){3,})$/;
const QUOTE_RE = /^\s{0,3}>\s?(.*)$/;
const UL_ITEM_RE = /^\s{0,3}[-*+]\s+(.*)$/;
const OL_ITEM_RE = /^\s{0,3}\d+[.)]\s+(.*)$/;
const TABLE_SEP_RE = /^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)*\|?\s*$/;

function splitPipeCells(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith('|')) trimmed = trimmed.slice(1);
  if (trimmed.endsWith('|') && !trimmed.endsWith('\\|')) trimmed = trimmed.slice(0, -1);
  const cells: string[] = [];
  let cur = '';
  for (let i = 0; i < trimmed.length; i++) {
    if (trimmed[i] === '\\' && trimmed[i + 1] === '|') {
      cur += '|';
      i++;
    } else if (trimmed[i] === '|') {
      cells.push(cur.trim());
      cur = '';
    } else {
      cur += trimmed[i];
    }
  }
  cells.push(cur.trim());
  return cells;
}

function isTableStart(lines: string[], idx: number): boolean {
  if (idx + 1 >= lines.length) return false;
  const header = lines[idx];
  const sep = lines[idx + 1];
  if (!header.includes('|') || !sep.includes('-')) return false;
  if (!TABLE_SEP_RE.test(sep)) return false;
  if (!sep.includes('|')) return false;
  const headerCells = splitPipeCells(header);
  const sepCells = splitPipeCells(sep);
  return headerCells.length > 0 && sepCells.length === headerCells.length;
}

function parseTableAligns(sepLine: string): TableAlign[] {
  return splitPipeCells(sepLine).map((cell) => {
    const t = cell.trim();
    const left = t.startsWith(':');
    const right = t.endsWith(':');
    if (left && right) return 'center';
    if (right) return 'right';
    if (left) return 'left';
    return null;
  });
}

function isBlockBoundary(lines: string[], idx: number): boolean {
  const line = lines[idx];
  if (!line.trim()) return true;
  if (FENCE_OPEN_RE.test(line)) return true;
  if (ATX_HEADING_RE.test(line)) return true;
  if (HR_RE.test(line)) return true;
  if (QUOTE_RE.test(line)) return true;
  if (UL_ITEM_RE.test(line) || OL_ITEM_RE.test(line)) return true;
  if (isTableStart(lines, idx)) return true;
  return false;
}

function isFenceCloseLine(trimmed: string, fenceChar: string, minLen: number): boolean {
  if (trimmed.length < minLen) return false;
  for (let k = 0; k < trimmed.length; k++) {
    if (trimmed[k] !== fenceChar) return false;
  }
  return true;
}

function parseMarkdownBlocks(source: string): MdBlock[] {
  if (!source) return [];
  const lines = source.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
  const blocks: MdBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i++;
      continue;
    }

    const startLine = i + 1;

    // 1. Fenced Code Block
    const fenceMatch = FENCE_OPEN_RE.exec(line);
    if (fenceMatch) {
      const fenceMarker = fenceMatch[1];
      const fenceChar = fenceMarker[0];
      const fenceLen = fenceMarker.length;
      const lang = fenceMatch[2] || '';
      const codeLines: string[] = [];
      i++;
      while (i < lines.length) {
        const closeLine = lines[i].trim();
        if (isFenceCloseLine(closeLine, fenceChar, fenceLen)) {
          i++;
          break;
        }
        codeLines.push(lines[i]);
        i++;
      }
      const endLine = Math.max(startLine, i);
      const code = codeLines.join('\n');
      const raw = lines.slice(startLine - 1, endLine).join('\n');
      blocks.push({
        index: blocks.length,
        kind: 'code',
        lang,
        code,
        startLine,
        endLine,
        raw,
        fingerprint: `code:${lang}:${code}`,
      });
      continue;
    }

    // 2. ATX Heading (#..######)
    const headingMatch = ATX_HEADING_RE.exec(line);
    if (headingMatch) {
      const level = Math.min(6, Math.max(1, headingMatch[1].length)) as 1 | 2 | 3 | 4 | 5 | 6;
      const titleText = (headingMatch[2] ?? '').trim();
      blocks.push({
        index: blocks.length,
        kind: 'heading',
        level,
        inlines: parseInlines(titleText),
        startLine,
        endLine: startLine,
        raw: line,
        fingerprint: `h${level}:${titleText}`,
      });
      i++;
      continue;
    }

    // 3. Horizontal Rule
    if (HR_RE.test(line)) {
      blocks.push({
        index: blocks.length,
        kind: 'hr',
        startLine,
        endLine: startLine,
        raw: line,
        fingerprint: 'hr',
      });
      i++;
      continue;
    }

    // 4. Pipe Table
    if (isTableStart(lines, i)) {
      const headerCells = splitPipeCells(lines[i]);
      const aligns = parseTableAligns(lines[i + 1]);
      const bodyRows: InlineNode[][][] = [];
      i += 2;
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        const rawCells = splitPipeCells(lines[i]);
        const normalized: InlineNode[][] = [];
        for (let c = 0; c < headerCells.length; c++) {
          normalized.push(parseInlines(rawCells[c] ?? ''));
        }
        bodyRows.push(normalized);
        i++;
      }
      const endLine = i;
      const raw = lines.slice(startLine - 1, endLine).join('\n');
      blocks.push({
        index: blocks.length,
        kind: 'table',
        headers: headerCells.map((c) => parseInlines(c)),
        aligns,
        rows: bodyRows,
        startLine,
        endLine,
        raw,
        fingerprint: `table:${raw.trim()}`,
      });
      continue;
    }

    // 5. Blockquote
    if (QUOTE_RE.test(line)) {
      const quoteLines: InlineNode[][] = [];
      while (i < lines.length) {
        const qm = QUOTE_RE.exec(lines[i]);
        if (!qm) break;
        quoteLines.push(parseInlines(qm[1]));
        i++;
      }
      const endLine = i;
      const raw = lines.slice(startLine - 1, endLine).join('\n');
      blocks.push({
        index: blocks.length,
        kind: 'blockquote',
        lines: quoteLines,
        startLine,
        endLine,
        raw,
        fingerprint: `quote:${raw.trim()}`,
      });
      continue;
    }

    // 6. Unordered or Ordered List
    const ulFirst = UL_ITEM_RE.exec(line);
    const olFirst = !ulFirst ? OL_ITEM_RE.exec(line) : null;
    if (ulFirst || olFirst) {
      const ordered = Boolean(olFirst);
      const itemRe = ordered ? OL_ITEM_RE : UL_ITEM_RE;
      const items: Array<{ inlines: InlineNode[]; checked: boolean | null }> = [];
      while (i < lines.length) {
        const m = itemRe.exec(lines[i]);
        if (!m) break;
        let body = m[1];
        let checked: boolean | null = null;
        const task = /^\[([ xX])\]\s+(.*)$/.exec(body);
        if (task) {
          checked = task[1].toLowerCase() === 'x';
          body = task[2];
        }
        items.push({ inlines: parseInlines(body), checked });
        i++;
      }
      const endLine = i;
      const raw = lines.slice(startLine - 1, endLine).join('\n');
      blocks.push({
        index: blocks.length,
        kind: 'list',
        ordered,
        items,
        startLine,
        endLine,
        raw,
        fingerprint: `list:${ordered ? 'ol' : 'ul'}:${raw.trim()}`,
      });
      continue;
    }

    // 7. Paragraph
    const paraLines: string[] = [line.trim()];
    i++;
    while (i < lines.length && !isBlockBoundary(lines, i)) {
      paraLines.push(lines[i].trim());
      i++;
    }
    const endLine = i;
    const joined = paraLines.join(' ');
    const raw = lines.slice(startLine - 1, endLine).join('\n');
    blocks.push({
      index: blocks.length,
      kind: 'paragraph',
      inlines: parseInlines(joined),
      startLine,
      endLine,
      raw,
      fingerprint: `p:${joined}`,
    });
  }

  return blocks;
}

// ---------- Block-Level Diff Alignment ----------

function alignMarkdownBlocks(left: MdBlock[], right: MdBlock[]): AlignedMdSlot[] {
  const m = left.length;
  const n = right.length;
  if (m === 0 && n === 0) return [];

  const emitGap = (
    slots: AlignedMdSlot[],
    lStart: number,
    lEnd: number,
    rStart: number,
    rEnd: number,
  ) => {
    const lCount = lEnd - lStart;
    const rCount = rEnd - rStart;
    const paired = Math.min(lCount, rCount);
    for (let k = 0; k < paired; k++) {
      const lb = left[lStart + k];
      const rb = right[rStart + k];
      slots.push({
        key: `chg-${lb.index}-${rb.index}`,
        status: 'changed',
        left: lb,
        right: rb,
      });
    }
    for (let k = paired; k < lCount; k++) {
      const lb = left[lStart + k];
      slots.push({
        key: `rem-${lb.index}`,
        status: 'removed',
        left: lb,
        right: null,
      });
    }
    for (let k = paired; k < rCount; k++) {
      const rb = right[rStart + k];
      slots.push({
        key: `add-${rb.index}`,
        status: 'added',
        left: null,
        right: rb,
      });
    }
  };

  // Exact LCS when document size fits budget; fast linear pairing fallback for massive docs
  const matches: Array<[number, number]> = [];
  if (m * n <= 250_000) {
    const cols = n + 1;
    const dp = new Int32Array((m + 1) * cols);
    for (let i = m - 1; i >= 0; i--) {
      const lf = left[i].fingerprint;
      for (let j = n - 1; j >= 0; j--) {
        if (lf === right[j].fingerprint) {
          dp[i * cols + j] = dp[(i + 1) * cols + (j + 1)] + 1;
        } else {
          const down = dp[(i + 1) * cols + j];
          const across = dp[i * cols + (j + 1)];
          dp[i * cols + j] = down >= across ? down : across;
        }
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (left[i].fingerprint === right[j].fingerprint) {
        matches.push([i, j]);
        i++;
        j++;
      } else if (dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)]) {
        i++;
      } else {
        j++;
      }
    }
  } else {
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (left[i].fingerprint === right[j].fingerprint) {
        matches.push([i, j]);
        i++;
        j++;
      } else if (i + 1 < m && left[i + 1].fingerprint === right[j].fingerprint) {
        i++;
      } else if (j + 1 < n && left[i].fingerprint === right[j + 1].fingerprint) {
        j++;
      } else {
        i++;
        j++;
      }
    }
  }

  const slots: AlignedMdSlot[] = [];
  let li = 0;
  let ri = 0;
  for (const [ml, mr] of matches) {
    if (ml > li || mr > ri) {
      emitGap(slots, li, ml, ri, mr);
    }
    slots.push({
      key: `eq-${left[ml].index}-${right[mr].index}`,
      status: 'equal',
      left: left[ml],
      right: right[mr],
    });
    li = ml + 1;
    ri = mr + 1;
  }
  if (li < m || ri < n) {
    emitGap(slots, li, m, ri, n);
  }
  return slots;
}

const leftBlocks = computed<MdBlock[]>(() => parseMarkdownBlocks(props.leftText));
const rightBlocks = computed<MdBlock[]>(() => parseMarkdownBlocks(props.rightText));
const allAlignedSlots = computed<AlignedMdSlot[]>(() =>
  alignMarkdownBlocks(leftBlocks.value, rightBlocks.value),
);

const diffsOnly = ref(false);
const syncScroll = ref(true);

const displayedSlots = computed<AlignedMdSlot[]>(() =>
  diffsOnly.value
    ? allAlignedSlots.value.filter((s) => s.status !== 'equal')
    : allAlignedSlots.value,
);

const diffStats = computed(() => {
  let changed = 0;
  let added = 0;
  let removed = 0;
  let equal = 0;
  for (const s of allAlignedSlots.value) {
    if (s.status === 'changed') changed++;
    else if (s.status === 'added') added++;
    else if (s.status === 'removed') removed++;
    else equal++;
  }
  return { changed, added, removed, equal };
});

// ---------- Synchronized Scroll Between Left & Right Preview Panes ----------

const leftPaneRef = ref<HTMLElement | null>(null);
const rightPaneRef = ref<HTMLElement | null>(null);
let scrollLockSide: 'left' | 'right' | null = null;

function onPaneScroll(source: 'left' | 'right') {
  if (!syncScroll.value) return;
  if (scrollLockSide && scrollLockSide !== source) return;
  const src = source === 'left' ? leftPaneRef.value : rightPaneRef.value;
  const dst = source === 'left' ? rightPaneRef.value : leftPaneRef.value;
  if (!src || !dst) return;

  scrollLockSide = source;
  const srcMax = Math.max(1, src.scrollHeight - src.clientHeight);
  const dstMax = Math.max(0, dst.scrollHeight - dst.clientHeight);
  const ratio = src.scrollTop / srcMax;
  dst.scrollTop = Math.round(ratio * dstMax);

  window.requestAnimationFrame(() => {
    if (scrollLockSide === source) {
      scrollLockSide = null;
    }
  });
}

function statusBadgeText(status: BlockDiffStatus, side: 'left' | 'right'): string {
  if (status === 'changed') return tr('已修改', 'Changed');
  if (status === 'added') return side === 'right' ? tr('新增', 'Added') : tr('右侧新增', 'Added on Right');
  if (status === 'removed') return side === 'left' ? tr('已删除', 'Removed') : tr('左侧独有', 'Removed on Right');
  return '';
}
</script>

<template>
  <div class="md-preview-root" data-testid="markdown-diff-preview">
    <!-- Top Preview Summary & Controls Bar -->
    <div class="md-preview-bar">
      <div class="md-preview-bar-left">
        <span class="md-preview-title">
          <Icon name="file" :size="13" />
          {{ tr('Markdown 预览对比', 'Markdown Preview') }}
        </span>
        <span class="stat-pill blue" data-testid="md-stat-changed">
          {{ tr('修改', 'Changed') }} {{ diffStats.changed }}
        </span>
        <span class="stat-pill green" data-testid="md-stat-added">
          {{ tr('新增', 'Added') }} {{ diffStats.added }}
        </span>
        <span class="stat-pill red" data-testid="md-stat-removed">
          {{ tr('删除', 'Removed') }} {{ diffStats.removed }}
        </span>
      </div>
      <div class="md-preview-bar-actions">
        <label class="md-toggle-check">
          <input
            v-model="syncScroll"
            type="checkbox"
            data-testid="chk-md-sync-scroll"
          />
          {{ tr('同步滚动', 'Sync Scroll') }}
        </label>
        <button
          type="button"
          class="btn sm"
          :class="{ active: diffsOnly }"
          data-testid="btn-md-diffs-only"
          @click="diffsOnly = !diffsOnly"
        >
          {{ tr('仅看差异块', 'Diffs Only') }}
        </button>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-md-preview-close"
          :title="tr('返回文本差异视图', 'Return to text diff view')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" /> {{ tr('退出预览', 'Close Preview') }}
        </button>
      </div>
    </div>

    <!-- Side-by-Side Synchronized Preview Panes -->
    <div class="md-panes-grid">
      <!-- Left Preview Pane -->
      <section class="md-pane" data-testid="md-pane-left">
        <header class="md-pane-header">
          <span class="side-pill left">{{ tr('左侧', 'Left') }}</span>
          <span class="md-pane-name" :title="leftTitle || tr('左侧文档', 'Left Document')">
            {{ leftTitle || tr('左侧文档', 'Left Document') }}
          </span>
        </header>
        <div
          ref="leftPaneRef"
          class="md-pane-scroll selectable"
          data-testid="md-scroll-left"
          @scroll.passive="onPaneScroll('left')"
        >
          <div v-if="displayedSlots.length === 0" class="md-empty-note">
            {{
              diffsOnly
                ? tr('未发现 Markdown 块级差异', 'No Markdown block differences')
                : tr('左侧暂无 Markdown 内容', 'No Markdown content on Left')
            }}
          </div>
          <template v-else>
            <article
              v-for="slot in displayedSlots"
              :key="`l-${slot.key}`"
              class="md-block-card"
              :class="[`st-${slot.status}`, { ghost: !slot.left }]"
              :data-md-status="slot.status"
            >
              <template v-if="slot.left">
                <div v-if="slot.status !== 'equal'" class="md-block-meta">
                  <span class="md-diff-badge" :class="`st-${slot.status}`">
                    {{ statusBadgeText(slot.status, 'left') }}
                  </span>
                  <button
                    type="button"
                    class="md-line-jump"
                    :title="tr('跳转至源码行', 'Jump to source line')"
                    @click="emit('jump-line', 'left', slot.left.startLine)"
                  >
                    L{{ slot.left.startLine }}
                  </button>
                </div>

                <!-- Heading -->
                <component
                  :is="`h${slot.left.level}`"
                  v-if="slot.left.kind === 'heading'"
                  class="md-heading"
                >
                  <template v-for="(node, ni) in slot.left.inlines" :key="ni">
                    <a
                      v-if="node.type === 'link'"
                      :href="node.href"
                      class="md-link"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <template v-for="(ch, ci) in node.children" :key="ci">
                        <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                        <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                        <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                        <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                        <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                        <template v-else>{{ ch.text }}</template>
                      </template>
                    </a>
                    <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                    <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                    <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                    <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                    <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                    <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                    <template v-else>{{ node.text }}</template>
                  </template>
                </component>

                <!-- Paragraph -->
                <p v-else-if="slot.left.kind === 'paragraph'" class="md-para">
                  <template v-for="(node, ni) in slot.left.inlines" :key="ni">
                    <a
                      v-if="node.type === 'link'"
                      :href="node.href"
                      class="md-link"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <template v-for="(ch, ci) in node.children" :key="ci">
                        <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                        <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                        <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                        <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                        <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                        <template v-else>{{ ch.text }}</template>
                      </template>
                    </a>
                    <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                    <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                    <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                    <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                    <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                    <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                    <template v-else>{{ node.text }}</template>
                  </template>
                </p>

                <!-- Fenced Code Block -->
                <div v-else-if="slot.left.kind === 'code'" class="md-code-wrap">
                  <div v-if="slot.left.lang" class="md-code-lang">{{ slot.left.lang }}</div>
                  <pre class="md-pre"><code>{{ slot.left.code }}</code></pre>
                </div>

                <!-- Ordered / Unordered List -->
                <component
                  :is="slot.left.ordered ? 'ol' : 'ul'"
                  v-else-if="slot.left.kind === 'list'"
                  class="md-list"
                >
                  <li v-for="(item, li) in slot.left.items" :key="li" class="md-list-item">
                    <span
                      v-if="item.checked !== null"
                      class="md-task-box"
                      :class="{ checked: item.checked }"
                      aria-hidden="true"
                    >
                      {{ item.checked ? '✓' : '' }}
                    </span>
                    <template v-for="(node, ni) in item.inlines" :key="ni">
                      <a
                        v-if="node.type === 'link'"
                        :href="node.href"
                        class="md-link"
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        <template v-for="(ch, ci) in node.children" :key="ci">
                          <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                          <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                          <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                          <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                          <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                          <template v-else>{{ ch.text }}</template>
                        </template>
                      </a>
                      <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                      <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                      <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                      <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                      <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                      <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                      <template v-else>{{ node.text }}</template>
                    </template>
                  </li>
                </component>

                <!-- Blockquote -->
                <blockquote v-else-if="slot.left.kind === 'blockquote'" class="md-quote">
                  <p v-for="(qLine, qi) in slot.left.lines" :key="qi" class="md-quote-line">
                    <template v-for="(node, ni) in qLine" :key="ni">
                      <a
                        v-if="node.type === 'link'"
                        :href="node.href"
                        class="md-link"
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        <template v-for="(ch, ci) in node.children" :key="ci">
                          <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                          <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                          <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                          <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                          <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                          <template v-else>{{ ch.text }}</template>
                        </template>
                      </a>
                      <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                      <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                      <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                      <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                      <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                      <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                      <template v-else>{{ node.text }}</template>
                    </template>
                  </p>
                </blockquote>

                <!-- Pipe Table -->
                <div v-else-if="slot.left.kind === 'table'" class="md-table-scroll">
                  <table class="md-table">
                    <thead>
                      <tr>
                        <th
                          v-for="(hCell, hi) in slot.left.headers"
                          :key="hi"
                          :style="slot.left.aligns[hi] ? { textAlign: slot.left.aligns[hi]! } : undefined"
                        >
                          <template v-for="(node, ni) in hCell" :key="ni">
                            <a
                              v-if="node.type === 'link'"
                              :href="node.href"
                              class="md-link"
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              <template v-for="(ch, ci) in node.children" :key="ci">
                                <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                                <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                                <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                                <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                                <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                                <template v-else>{{ ch.text }}</template>
                              </template>
                            </a>
                            <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                            <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                            <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                            <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                            <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                            <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                            <template v-else>{{ node.text }}</template>
                          </template>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      <tr v-for="(row, ri) in slot.left.rows" :key="ri">
                        <td
                          v-for="(cell, ci) in row"
                          :key="ci"
                          :style="slot.left.aligns[ci] ? { textAlign: slot.left.aligns[ci]! } : undefined"
                        >
                          <template v-for="(node, ni) in cell" :key="ni">
                            <a
                              v-if="node.type === 'link'"
                              :href="node.href"
                              class="md-link"
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              <template v-for="(ch, subi) in node.children" :key="subi">
                                <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                                <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                                <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                                <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                                <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                                <template v-else>{{ ch.text }}</template>
                              </template>
                            </a>
                            <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                            <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                            <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                            <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                            <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                            <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                            <template v-else>{{ node.text }}</template>
                          </template>
                        </td>
                      </tr>
                    </tbody>
                  </table>
                </div>

                <!-- Horizontal Rule -->
                <hr v-else-if="slot.left.kind === 'hr'" class="md-hr" />
              </template>
              <div v-else class="md-ghost-slot">
                {{ statusBadgeText(slot.status, 'left') }}
              </div>
            </article>
          </template>
        </div>
      </section>

      <!-- Right Preview Pane -->
      <section class="md-pane" data-testid="md-pane-right">
        <header class="md-pane-header">
          <span class="side-pill right">{{ tr('右侧', 'Right') }}</span>
          <span class="md-pane-name" :title="rightTitle || tr('右侧文档', 'Right Document')">
            {{ rightTitle || tr('右侧文档', 'Right Document') }}
          </span>
        </header>
        <div
          ref="rightPaneRef"
          class="md-pane-scroll selectable"
          data-testid="md-scroll-right"
          @scroll.passive="onPaneScroll('right')"
        >
          <div v-if="displayedSlots.length === 0" class="md-empty-note">
            {{
              diffsOnly
                ? tr('未发现 Markdown 块级差异', 'No Markdown block differences')
                : tr('右侧暂无 Markdown 内容', 'No Markdown content on Right')
            }}
          </div>
          <template v-else>
            <article
              v-for="slot in displayedSlots"
              :key="`r-${slot.key}`"
              class="md-block-card"
              :class="[`st-${slot.status}`, { ghost: !slot.right }]"
              :data-md-status="slot.status"
            >
              <template v-if="slot.right">
                <div v-if="slot.status !== 'equal'" class="md-block-meta">
                  <span class="md-diff-badge" :class="`st-${slot.status}`">
                    {{ statusBadgeText(slot.status, 'right') }}
                  </span>
                  <button
                    type="button"
                    class="md-line-jump"
                    :title="tr('跳转至源码行', 'Jump to source line')"
                    @click="emit('jump-line', 'right', slot.right.startLine)"
                  >
                    R{{ slot.right.startLine }}
                  </button>
                </div>

                <!-- Heading -->
                <component
                  :is="`h${slot.right.level}`"
                  v-if="slot.right.kind === 'heading'"
                  class="md-heading"
                >
                  <template v-for="(node, ni) in slot.right.inlines" :key="ni">
                    <a
                      v-if="node.type === 'link'"
                      :href="node.href"
                      class="md-link"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <template v-for="(ch, ci) in node.children" :key="ci">
                        <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                        <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                        <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                        <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                        <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                        <template v-else>{{ ch.text }}</template>
                      </template>
                    </a>
                    <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                    <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                    <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                    <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                    <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                    <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                    <template v-else>{{ node.text }}</template>
                  </template>
                </component>

                <!-- Paragraph -->
                <p v-else-if="slot.right.kind === 'paragraph'" class="md-para">
                  <template v-for="(node, ni) in slot.right.inlines" :key="ni">
                    <a
                      v-if="node.type === 'link'"
                      :href="node.href"
                      class="md-link"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <template v-for="(ch, ci) in node.children" :key="ci">
                        <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                        <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                        <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                        <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                        <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                        <template v-else>{{ ch.text }}</template>
                      </template>
                    </a>
                    <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                    <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                    <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                    <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                    <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                    <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                    <template v-else>{{ node.text }}</template>
                  </template>
                </p>

                <!-- Fenced Code Block -->
                <div v-else-if="slot.right.kind === 'code'" class="md-code-wrap">
                  <div v-if="slot.right.lang" class="md-code-lang">{{ slot.right.lang }}</div>
                  <pre class="md-pre"><code>{{ slot.right.code }}</code></pre>
                </div>

                <!-- Ordered / Unordered List -->
                <component
                  :is="slot.right.ordered ? 'ol' : 'ul'"
                  v-else-if="slot.right.kind === 'list'"
                  class="md-list"
                >
                  <li v-for="(item, li) in slot.right.items" :key="li" class="md-list-item">
                    <span
                      v-if="item.checked !== null"
                      class="md-task-box"
                      :class="{ checked: item.checked }"
                      aria-hidden="true"
                    >
                      {{ item.checked ? '✓' : '' }}
                    </span>
                    <template v-for="(node, ni) in item.inlines" :key="ni">
                      <a
                        v-if="node.type === 'link'"
                        :href="node.href"
                        class="md-link"
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        <template v-for="(ch, ci) in node.children" :key="ci">
                          <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                          <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                          <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                          <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                          <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                          <template v-else>{{ ch.text }}</template>
                        </template>
                      </a>
                      <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                      <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                      <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                      <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                      <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                      <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                      <template v-else>{{ node.text }}</template>
                    </template>
                  </li>
                </component>

                <!-- Blockquote -->
                <blockquote v-else-if="slot.right.kind === 'blockquote'" class="md-quote">
                  <p v-for="(qLine, qi) in slot.right.lines" :key="qi" class="md-quote-line">
                    <template v-for="(node, ni) in qLine" :key="ni">
                      <a
                        v-if="node.type === 'link'"
                        :href="node.href"
                        class="md-link"
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        <template v-for="(ch, ci) in node.children" :key="ci">
                          <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                          <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                          <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                          <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                          <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                          <template v-else>{{ ch.text }}</template>
                        </template>
                      </a>
                      <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                      <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                      <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                      <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                      <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                      <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                      <template v-else>{{ node.text }}</template>
                    </template>
                  </p>
                </blockquote>

                <!-- Pipe Table -->
                <div v-else-if="slot.right.kind === 'table'" class="md-table-scroll">
                  <table class="md-table">
                    <thead>
                      <tr>
                        <th
                          v-for="(hCell, hi) in slot.right.headers"
                          :key="hi"
                          :style="slot.right.aligns[hi] ? { textAlign: slot.right.aligns[hi]! } : undefined"
                        >
                          <template v-for="(node, ni) in hCell" :key="ni">
                            <a
                              v-if="node.type === 'link'"
                              :href="node.href"
                              class="md-link"
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              <template v-for="(ch, ci) in node.children" :key="ci">
                                <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                                <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                                <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                                <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                                <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                                <template v-else>{{ ch.text }}</template>
                              </template>
                            </a>
                            <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                            <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                            <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                            <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                            <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                            <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                            <template v-else>{{ node.text }}</template>
                          </template>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      <tr v-for="(row, ri) in slot.right.rows" :key="ri">
                        <td
                          v-for="(cell, ci) in row"
                          :key="ci"
                          :style="slot.right.aligns[ci] ? { textAlign: slot.right.aligns[ci]! } : undefined"
                        >
                          <template v-for="(node, ni) in cell" :key="ni">
                            <a
                              v-if="node.type === 'link'"
                              :href="node.href"
                              class="md-link"
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              <template v-for="(ch, subi) in node.children" :key="subi">
                                <code v-if="ch.type === 'code'" class="md-inline-code">{{ ch.text }}</code>
                                <strong v-else-if="ch.type === 'strong'">{{ ch.text }}</strong>
                                <em v-else-if="ch.type === 'em'">{{ ch.text }}</em>
                                <strong v-else-if="ch.type === 'strongEm'"><em>{{ ch.text }}</em></strong>
                                <del v-else-if="ch.type === 'del'">{{ ch.text }}</del>
                                <template v-else>{{ ch.text }}</template>
                              </template>
                            </a>
                            <span v-else-if="node.type === 'imageAlt'" class="md-img-badge">[{{ node.alt }}]</span>
                            <code v-else-if="node.type === 'code'" class="md-inline-code">{{ node.text }}</code>
                            <strong v-else-if="node.type === 'strong'">{{ node.text }}</strong>
                            <em v-else-if="node.type === 'em'">{{ node.text }}</em>
                            <strong v-else-if="node.type === 'strongEm'"><em>{{ node.text }}</em></strong>
                            <del v-else-if="node.type === 'del'">{{ node.text }}</del>
                            <template v-else>{{ node.text }}</template>
                          </template>
                        </td>
                      </tr>
                    </tbody>
                  </table>
                </div>

                <!-- Horizontal Rule -->
                <hr v-else-if="slot.right.kind === 'hr'" class="md-hr" />
              </template>
              <div v-else class="md-ghost-slot">
                {{ statusBadgeText(slot.status, 'right') }}
              </div>
            </article>
          </template>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.md-preview-root {
  flex: 1;
  min-height: 0;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  color: var(--text-primary);
  overflow: hidden;
}

.md-preview-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.md-preview-bar-left,
.md-preview-bar-actions {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 7px;
  min-width: 0;
}

.md-preview-title {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12.5px;
  font-weight: 700;
  color: var(--text-primary);
}

.md-toggle-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
}

.md-panes-grid {
  flex: 1;
  min-height: 0;
  min-width: 0;
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 1px;
  background: var(--border);
  overflow: hidden;
}

.md-pane {
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  overflow: hidden;
}

.md-pane-header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  min-width: 0;
}

.md-pane-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}

.md-pane-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 12px 16px 24px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.md-empty-note {
  padding: 32px 16px;
  text-align: center;
  color: var(--text-muted);
  font-size: 12.5px;
}

.md-block-card {
  position: relative;
  min-width: 0;
  padding: 6px 10px;
  border-radius: 6px;
  border-inline-start: 3px solid transparent;
  overflow-wrap: anywhere;
}

.md-block-card.st-changed {
  border-inline-start-color: var(--diff-blue);
  background: color-mix(in srgb, var(--diff-blue-bg) 72%, transparent);
}

.md-block-card.st-added {
  border-inline-start-color: var(--diff-green);
  background: color-mix(in srgb, var(--diff-green-bg) 78%, transparent);
}

.md-block-card.st-removed {
  border-inline-start-color: var(--diff-red);
  background: color-mix(in srgb, var(--diff-red-bg) 78%, transparent);
}

.md-block-card.ghost {
  background: var(--hatch-bg);
  border-inline-start-style: dashed;
  opacity: 0.72;
  padding: 8px 10px;
}

.md-ghost-slot {
  font-size: 11px;
  font-style: italic;
  color: var(--text-muted);
}

.md-block-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  margin-bottom: 4px;
}

.md-diff-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 9px;
  font-size: 10.5px;
  font-weight: 700;
  line-height: 1.4;
}

.md-diff-badge.st-changed {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}

.md-diff-badge.st-added {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}

.md-diff-badge.st-removed {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}

.md-line-jump {
  border: 1px solid var(--border);
  border-radius: 4px;
  background: var(--bg-surface);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 10.5px;
  padding: 0 5px;
  line-height: 1.5;
  cursor: pointer;
}

.md-line-jump:hover {
  color: var(--accent-text);
  border-color: var(--accent);
}

/* Rendered Markdown Typography */
.md-heading {
  margin: 2px 0;
  font-weight: 700;
  color: var(--text-primary);
  line-height: 1.35;
}

h1.md-heading {
  font-size: 1.45em;
  padding-bottom: 4px;
  border-bottom: 1px solid var(--border-subtle);
}

h2.md-heading {
  font-size: 1.28em;
  padding-bottom: 3px;
  border-bottom: 1px solid var(--border-subtle);
}

h3.md-heading {
  font-size: 1.14em;
}

h4.md-heading {
  font-size: 1.04em;
}

h5.md-heading,
h6.md-heading {
  font-size: 0.96em;
  color: var(--text-secondary);
}

.md-para {
  margin: 0;
  line-height: 1.62;
  color: var(--text-primary);
}

.md-inline-code {
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 0.9em;
  color: var(--text-primary);
}

.md-link {
  color: var(--accent-text);
  text-decoration: underline;
  text-underline-offset: 2px;
}

.md-link:hover {
  color: var(--accent-hover);
}

.md-img-badge {
  display: inline-flex;
  align-items: center;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--bg-elevated);
  border: 1px dashed var(--border-strong);
  color: var(--text-secondary);
  font-size: 11px;
}

.md-code-wrap {
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-surface);
  overflow: hidden;
}

.md-code-lang {
  padding: 2px 9px;
  font-family: var(--font-mono);
  font-size: 10.5px;
  color: var(--text-muted);
  background: var(--bg-gutter);
  border-bottom: 1px solid var(--border-subtle);
}

.md-pre {
  margin: 0;
  padding: 9px 11px;
  overflow-x: auto;
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-primary);
}

.md-list {
  margin: 0;
  padding-inline-start: 20px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  line-height: 1.55;
}

.md-list-item {
  color: var(--text-primary);
}

.md-task-box {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  margin-inline-end: 5px;
  border-radius: 3px;
  border: 1px solid var(--border-strong);
  background: var(--bg-input);
  font-size: 10px;
  font-weight: 700;
  vertical-align: middle;
}

.md-task-box.checked {
  background: var(--accent-soft);
  border-color: var(--accent);
  color: var(--accent-text);
}

.md-quote {
  margin: 0;
  padding: 6px 12px;
  border-inline-start: 3px solid var(--border-strong);
  background: var(--bg-surface);
  border-radius: 0 5px 5px 0;
  color: var(--text-secondary);
}

.md-quote-line {
  margin: 2px 0;
  line-height: 1.55;
}

.md-table-scroll {
  width: 100%;
  overflow-x: auto;
}

.md-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}

.md-table th,
.md-table td {
  padding: 5px 9px;
  border: 1px solid var(--border);
  vertical-align: top;
}

.md-table th {
  background: var(--bg-surface);
  font-weight: 700;
  color: var(--text-primary);
}

.md-table td {
  background: var(--bg-panel);
  color: var(--text-primary);
}

.md-hr {
  border: none;
  border-top: 1px solid var(--border-strong);
  margin: 6px 0;
}
</style>
