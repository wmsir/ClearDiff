import { computed, ref, type ComputedRef, type Ref } from 'vue';

export type FoldSide = 'left' | 'right';

export type FoldRegionKind =
  | 'block'
  | 'function'
  | 'class'
  | 'comment'
  | 'indent'
  | 'tag'
  | 'section';

export interface FoldRegion {
  id: string;
  /** 1-based inclusive start line (header line remains visible when collapsed). */
  startLine: number;
  /** 1-based inclusive end line (hidden when collapsed). */
  endLine: number;
  /** Nesting depth (0 = top-level). */
  depth: number;
  kind: FoldRegionKind;
  label: string;
}

export interface FoldLineLink {
  leftLine: number;
  rightLine: number;
}

export interface UseCodeFoldSyncOptions {
  leftLines?: Ref<string[]> | string[];
  rightLines?: Ref<string[]> | string[];
  language?: Ref<string> | string;
  syncFold?: boolean;
  lineLinks?: Ref<FoldLineLink[]> | FoldLineLink[];
}

function normalizeLang(language: string): string {
  const lower = (language || '').trim().toLowerCase();
  return lower.startsWith('.') ? lower.slice(1) : lower;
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

function classifyHeaderKind(line: string): FoldRegionKind {
  const trimmed = line.trim();
  if (/^(?:export\s+)?(?:default\s+)?(?:abstract\s+)?(?:public\s+|private\s+|protected\s+)?(?:class|struct|interface|trait|impl|enum|record)\b/.test(trimmed)) {
    return 'class';
  }
  if (/^(?:export\s+)?(?:default\s+)?(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:function|fn|func|def)\b/.test(trimmed)) {
    return 'function';
  }
  if (/=>\s*\{/.test(trimmed) || /\)\s*(?::[^{;]+)?\{/.test(trimmed)) {
    return 'function';
  }
  return 'block';
}

function cleanFoldLabel(line: string): string {
  return line.trim().replace(/\{+$/, '').replace(/\s+/g, ' ').slice(0, 80);
}

function dedupeAndSortRegions(regions: FoldRegion[]): FoldRegion[] {
  const byStart = new Map<number, FoldRegion>();
  for (const r of regions) {
    if (r.startLine < 1 || r.endLine <= r.startLine) continue;
    const prev = byStart.get(r.startLine);
    if (!prev || r.endLine > prev.endLine) {
      byStart.set(r.startLine, r);
    }
  }
  return Array.from(byStart.values()).sort(
    (a, b) => a.startLine - b.startLine || b.endLine - a.endLine,
  );
}

function computeIndentFoldRegions(lines: readonly string[]): FoldRegion[] {
  const regions: FoldRegion[] = [];
  const total = lines.length;

  for (let i = 0; i < total; i++) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const baseIndent = measureIndent(lines[i]);

    // Find next non-blank line
    let nextIdx = i + 1;
    while (nextIdx < total && !lines[nextIdx].trim()) nextIdx++;
    if (nextIdx >= total) continue;
    const nextIndent = measureIndent(lines[nextIdx]);
    if (nextIndent <= baseIndent) continue;

    let lastContent = nextIdx;
    let j = nextIdx + 1;
    while (j < total) {
      const t = lines[j].trim();
      if (!t) {
        j++;
        continue;
      }
      const ind = measureIndent(lines[j]);
      if (ind <= baseIndent && !t.startsWith('#')) break;
      if (ind > baseIndent) lastContent = j;
      j++;
    }

    if (lastContent > i) {
      const kind: FoldRegionKind = /^(?:class)\b/.test(trimmed)
        ? 'class'
        : /^(?:async\s+)?def\b/.test(trimmed)
          ? 'function'
          : 'indent';
      const depth = Math.floor(baseIndent / 2);
      regions.push({
        id: `indent:${i + 1}-${lastContent + 1}`,
        startLine: i + 1,
        endLine: lastContent + 1,
        depth,
        kind,
        label: cleanFoldLabel(trimmed),
      });
    }
  }

  return dedupeAndSortRegions(regions);
}

function computeSectionFoldRegions(lines: readonly string[], lang: string): FoldRegion[] {
  const regions: FoldRegion[] = [];
  const total = lines.length;

  if (lang === 'markdown' || lang === 'md') {
    const stack: Array<{ level: number; startIdx: number; label: string }> = [];
    let fenceStart: number | null = null;
    for (let i = 0; i < total; i++) {
      const trimmed = lines[i].trim();
      if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
        if (fenceStart === null) {
          fenceStart = i;
        } else {
          if (i > fenceStart) {
            regions.push({
              id: `fence:${fenceStart + 1}-${i + 1}`,
              startLine: fenceStart + 1,
              endLine: i + 1,
              depth: stack.length,
              kind: 'block',
              label: cleanFoldLabel(lines[fenceStart]),
            });
          }
          fenceStart = null;
        }
        continue;
      }
      if (fenceStart !== null) continue;
      const heading = trimmed.match(/^(#{1,6})\s+(.+)/);
      if (heading) {
        const level = heading[1].length;
        while (stack.length > 0 && stack[stack.length - 1].level >= level) {
          const prev = stack.pop()!;
          let endIdx = i - 1;
          while (endIdx > prev.startIdx && !lines[endIdx].trim()) endIdx--;
          if (endIdx > prev.startIdx) {
            regions.push({
              id: `md:${prev.startIdx + 1}-${endIdx + 1}`,
              startLine: prev.startIdx + 1,
              endLine: endIdx + 1,
              depth: prev.level - 1,
              kind: 'section',
              label: prev.label,
            });
          }
        }
        stack.push({ level, startIdx: i, label: heading[2].trim() });
      }
    }
    while (stack.length > 0) {
      const prev = stack.pop()!;
      let endIdx = total - 1;
      while (endIdx > prev.startIdx && !lines[endIdx].trim()) endIdx--;
      if (endIdx > prev.startIdx) {
        regions.push({
          id: `md:${prev.startIdx + 1}-${endIdx + 1}`,
          startLine: prev.startIdx + 1,
          endLine: endIdx + 1,
          depth: prev.level - 1,
          kind: 'section',
          label: prev.label,
        });
      }
    }
    return dedupeAndSortRegions(regions);
  }

  // TOML / INI [section] headers
  for (let i = 0; i < total; i++) {
    const trimmed = lines[i].trim();
    if (!trimmed.startsWith('[')) continue;
    let endIdx = i;
    let j = i + 1;
    while (j < total) {
      const t = lines[j].trim();
      if (t.startsWith('[')) break;
      if (t) endIdx = j;
      j++;
    }
    if (endIdx > i) {
      regions.push({
        id: `sec:${i + 1}-${endIdx + 1}`,
        startLine: i + 1,
        endLine: endIdx + 1,
        depth: 0,
        kind: 'section',
        label: cleanFoldLabel(trimmed),
      });
    }
  }
  return dedupeAndSortRegions(regions);
}

const VOID_HTML_TAGS = new Set([
  'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param',
  'source', 'track', 'wbr',
]);

function computeTagFoldRegions(lines: readonly string[], includeScriptBraces: boolean): FoldRegion[] {
  const regions: FoldRegion[] = [];
  const stack: Array<{ tag: string; startIdx: number; label: string }> = [];

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const tagRe = /<\/?([A-Za-z][A-Za-z0-9:-]*)(?:\s[^<>]*?)?\/?>/g;
    let m: RegExpExecArray | null = tagRe.exec(line);
    while (m) {
      const raw = m[0];
      const tag = m[1].toLowerCase();
      if (raw.startsWith('</')) {
        for (let s = stack.length - 1; s >= 0; s--) {
          if (stack[s].tag === tag) {
            const opened = stack.splice(s, 1)[0];
            if (i > opened.startIdx) {
              regions.push({
                id: `tag:${opened.startIdx + 1}-${i + 1}`,
                startLine: opened.startIdx + 1,
                endLine: i + 1,
                depth: stack.length,
                kind: 'tag',
                label: opened.label,
              });
            }
            break;
          }
        }
      } else if (!raw.endsWith('/>') && !VOID_HTML_TAGS.has(tag)) {
        stack.push({ tag, startIdx: i, label: cleanFoldLabel(line) });
      }
      m = tagRe.exec(line);
    }
  }

  if (includeScriptBraces) {
    const braceRegions = computeBraceFoldRegions(lines, 'typescript');
    regions.push(...braceRegions);
  }

  return dedupeAndSortRegions(regions);
}

function computeBraceFoldRegions(lines: readonly string[], lang: string): FoldRegion[] {
  const regions: FoldRegion[] = [];
  const isRust = lang === 'rust' || lang === 'rs';
  const allowBrackets = lang === 'json' || lang === 'jsonc' || lang === 'json5';
  const braceStack: Array<{ ch: '{' | '['; startIdx: number; depth: number }> = [];

  let inBlockComment = false;
  let commentStartIdx = -1;
  let inBacktick = false;
  let lineCommentStart = -1;
  let lineCommentCount = 0;

  const flushLineComments = (endIdx: number) => {
    if (lineCommentCount >= 3 && lineCommentStart >= 0 && endIdx > lineCommentStart) {
      regions.push({
        id: `comment:${lineCommentStart + 1}-${endIdx + 1}`,
        startLine: lineCommentStart + 1,
        endLine: endIdx + 1,
        depth: braceStack.length,
        kind: 'comment',
        label: cleanFoldLabel(lines[lineCommentStart]),
      });
    }
    lineCommentStart = -1;
    lineCommentCount = 0;
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!inBlockComment && !inBacktick && trimmed.startsWith('//')) {
      if (lineCommentStart < 0) lineCommentStart = i;
      lineCommentCount++;
      continue;
    } else {
      flushLineComments(i - 1);
    }

    let j = 0;
    while (j < line.length) {
      const ch = line[j];
      if (inBlockComment) {
        if (ch === '*' && line[j + 1] === '/') {
          inBlockComment = false;
          if (commentStartIdx >= 0 && i > commentStartIdx) {
            regions.push({
              id: `comment:${commentStartIdx + 1}-${i + 1}`,
              startLine: commentStartIdx + 1,
              endLine: i + 1,
              depth: braceStack.length,
              kind: 'comment',
              label: cleanFoldLabel(lines[commentStartIdx]),
            });
          }
          commentStartIdx = -1;
          j += 2;
          continue;
        }
        j++;
        continue;
      }
      if (inBacktick) {
        if (ch === '\\' && j + 1 < line.length) j += 2;
        else if (ch === '`') {
          inBacktick = false;
          j++;
        } else j++;
        continue;
      }
      if (ch === '/' && line[j + 1] === '/') break;
      if (ch === '/' && line[j + 1] === '*') {
        inBlockComment = true;
        commentStartIdx = i;
        j += 2;
        continue;
      }
      if (ch === '`') {
        inBacktick = true;
        j++;
        continue;
      }
      if (ch === '"') {
        j++;
        while (j < line.length) {
          if (line[j] === '\\' && j + 1 < line.length) j += 2;
          else if (line[j] === '"') {
            j++;
            break;
          } else j++;
        }
        continue;
      }
      if (ch === "'" && !isRust) {
        j++;
        while (j < line.length) {
          if (line[j] === '\\' && j + 1 < line.length) j += 2;
          else if (line[j] === "'") {
            j++;
            break;
          } else j++;
        }
        continue;
      }

      if (ch === '{' || (allowBrackets && ch === '[')) {
        braceStack.push({ ch, startIdx: i, depth: braceStack.length });
      } else if (ch === '}' || (allowBrackets && ch === ']')) {
        const want = ch === '}' ? '{' : '[';
        for (let s = braceStack.length - 1; s >= 0; s--) {
          if (braceStack[s].ch === want) {
            const open = braceStack.splice(s, 1)[0];
            if (i > open.startIdx) {
              regions.push({
                id: `brace:${open.startIdx + 1}-${i + 1}`,
                startLine: open.startIdx + 1,
                endLine: i + 1,
                depth: open.depth,
                kind: classifyHeaderKind(lines[open.startIdx]),
                label: cleanFoldLabel(lines[open.startIdx]),
              });
            }
            break;
          }
        }
      }
      j++;
    }
  }

  flushLineComments(lines.length - 1);
  return dedupeAndSortRegions(regions);
}

function computeSqlFoldRegions(lines: readonly string[]): FoldRegion[] {
  const regions: FoldRegion[] = [];
  const parenStack: number[] = [];
  const beginStack: number[] = [];

  for (let i = 0; i < lines.length; i++) {
    const code = lines[i].replace(/--.*$/, '');
    const upper = code.toUpperCase();
    if (/\bBEGIN\b/.test(upper)) beginStack.push(i);
    if (/\bEND\b/.test(upper) && beginStack.length > 0) {
      const startIdx = beginStack.pop()!;
      if (i > startIdx) {
        regions.push({
          id: `sql:${startIdx + 1}-${i + 1}`,
          startLine: startIdx + 1,
          endLine: i + 1,
          depth: beginStack.length,
          kind: 'block',
          label: cleanFoldLabel(lines[startIdx]),
        });
      }
    }
    for (let c = 0; c < code.length; c++) {
      if (code[c] === '(') parenStack.push(i);
      else if (code[c] === ')' && parenStack.length > 0) {
        const startIdx = parenStack.pop()!;
        if (i > startIdx) {
          regions.push({
            id: `sqlp:${startIdx + 1}-${i + 1}`,
            startLine: startIdx + 1,
            endLine: i + 1,
            depth: parenStack.length,
            kind: 'block',
            label: cleanFoldLabel(lines[startIdx]),
          });
        }
      }
    }
  }

  return dedupeAndSortRegions(regions);
}

/**
 * Detect foldable structural regions (braces, indentation, tags, sections, comments)
 * for any supported language.
 */
export function computeFoldRegions(lines: readonly string[], language = 'plaintext'): FoldRegion[] {
  if (!lines || lines.length < 2) return [];
  const lang = normalizeLang(language);
  if (lang === 'python' || lang === 'py' || lang === 'yaml' || lang === 'yml') {
    return computeIndentFoldRegions(lines);
  }
  if (lang === 'toml' || lang === 'ini' || lang === 'markdown' || lang === 'md') {
    return computeSectionFoldRegions(lines, lang);
  }
  if (lang === 'vue' || lang === 'html' || lang === 'htm' || lang === 'xml') {
    return computeTagFoldRegions(lines, lang === 'vue' || lang === 'html' || lang === 'htm');
  }
  if (lang === 'sql') {
    return computeSqlFoldRegions(lines);
  }
  return computeBraceFoldRegions(lines, lang);
}

export function findMatchingFoldRegion(
  sourceRegion: FoldRegion,
  targetRegions: readonly FoldRegion[],
  lineLinks: readonly FoldLineLink[] = [],
  sourceSide: FoldSide = 'left',
): FoldRegion | null {
  if (targetRegions.length === 0) return null;

  // 1. Prefer explicit aligned diff line links
  if (lineLinks.length > 0) {
    let mappedTargetLine: number | null = null;
    for (const link of lineLinks) {
      if (sourceSide === 'left' && link.leftLine === sourceRegion.startLine) {
        mappedTargetLine = link.rightLine;
        break;
      }
      if (sourceSide === 'right' && link.rightLine === sourceRegion.startLine) {
        mappedTargetLine = link.leftLine;
        break;
      }
    }
    if (mappedTargetLine !== null) {
      const exact = targetRegions.find((r) => r.startLine === mappedTargetLine);
      if (exact) return exact;
      const nearby = targetRegions.find(
        (r) => Math.abs(r.startLine - mappedTargetLine!) <= 2 && r.kind === sourceRegion.kind,
      );
      if (nearby) return nearby;
    }
  }

  // 2. Match identical normalized header label + kind + depth
  if (sourceRegion.label) {
    const byLabel = targetRegions.find(
      (r) =>
        r.label === sourceRegion.label &&
        r.kind === sourceRegion.kind &&
        r.depth === sourceRegion.depth,
    );
    if (byLabel) return byLabel;
  }

  // 3. Fallback to same start line & kind
  const byStart = targetRegions.find(
    (r) => r.startLine === sourceRegion.startLine && r.kind === sourceRegion.kind,
  );
  if (byStart) return byStart;

  return null;
}

export function computeHiddenLineSet(
  regions: readonly FoldRegion[],
  collapsedStartLines: ReadonlySet<number>,
): Set<number> {
  const hidden = new Set<number>();
  if (collapsedStartLines.size === 0) return hidden;
  for (const region of regions) {
    if (!collapsedStartLines.has(region.startLine)) continue;
    for (let line = region.startLine + 1; line <= region.endLine; line++) {
      hidden.add(line);
    }
  }
  return hidden;
}

export interface CodeFoldSyncApi {
  syncFold: Ref<boolean>;
  leftRegions: ComputedRef<FoldRegion[]>;
  rightRegions: ComputedRef<FoldRegion[]>;
  collapsedLeft: Ref<Set<number>>;
  collapsedRight: Ref<Set<number>>;
  leftVisibleLines: ComputedRef<number[]>;
  rightVisibleLines: ComputedRef<number[]>;
  visibleLines(side: FoldSide): number[];
  isLineHidden(side: FoldSide, line: number): boolean;
  isCollapsed(side: FoldSide, startLine: number): boolean;
  getFoldedSummary(side: FoldSide, startLine: number): { hiddenCount: number; endLine: number } | null;
  toggleFold(side: FoldSide, startLine: number): boolean;
  setFold(side: FoldSide, startLine: number, collapsed: boolean): void;
  foldAll(side?: FoldSide, maxDepth?: number): void;
  unfoldAll(side?: FoldSide): void;
  updateLines(side: FoldSide, lines: string[]): void;
  setLanguage(language: string): void;
  setLineLinks(links: FoldLineLink[]): void;
}

export function useCodeFoldSync(options: UseCodeFoldSyncOptions = {}): CodeFoldSyncApi {
  const leftLinesRef: Ref<string[]> = Array.isArray(options.leftLines)
    ? ref([...options.leftLines])
    : options.leftLines ?? ref<string[]>([]);
  const rightLinesRef: Ref<string[]> = Array.isArray(options.rightLines)
    ? ref([...options.rightLines])
    : options.rightLines ?? ref<string[]>([]);
  const langRef: Ref<string> =
    typeof options.language === 'string'
      ? ref(options.language)
      : options.language ?? ref('plaintext');
  const lineLinksRef: Ref<FoldLineLink[]> = Array.isArray(options.lineLinks)
    ? ref([...options.lineLinks])
    : options.lineLinks ?? ref<FoldLineLink[]>([]);

  const syncFold = ref(options.syncFold ?? true);
  const collapsedLeft = ref<Set<number>>(new Set());
  const collapsedRight = ref<Set<number>>(new Set());

  const leftRegions = computed(() => computeFoldRegions(leftLinesRef.value, langRef.value));
  const rightRegions = computed(() => computeFoldRegions(rightLinesRef.value, langRef.value));

  const leftHiddenSet = computed(() => computeHiddenLineSet(leftRegions.value, collapsedLeft.value));
  const rightHiddenSet = computed(() =>
    computeHiddenLineSet(rightRegions.value, collapsedRight.value),
  );

  const leftVisibleLines = computed(() => {
    const out: number[] = [];
    const hidden = leftHiddenSet.value;
    for (let line = 1; line <= leftLinesRef.value.length; line++) {
      if (!hidden.has(line)) out.push(line);
    }
    return out;
  });

  const rightVisibleLines = computed(() => {
    const out: number[] = [];
    const hidden = rightHiddenSet.value;
    for (let line = 1; line <= rightLinesRef.value.length; line++) {
      if (!hidden.has(line)) out.push(line);
    }
    return out;
  });

  function visibleLines(side: FoldSide): number[] {
    return side === 'left' ? leftVisibleLines.value : rightVisibleLines.value;
  }

  function isLineHidden(side: FoldSide, line: number): boolean {
    return side === 'left' ? leftHiddenSet.value.has(line) : rightHiddenSet.value.has(line);
  }

  function isCollapsed(side: FoldSide, startLine: number): boolean {
    return side === 'left'
      ? collapsedLeft.value.has(startLine)
      : collapsedRight.value.has(startLine);
  }

  function getFoldedSummary(
    side: FoldSide,
    startLine: number,
  ): { hiddenCount: number; endLine: number } | null {
    if (!isCollapsed(side, startLine)) return null;
    const regions = side === 'left' ? leftRegions.value : rightRegions.value;
    const region = regions.find((r) => r.startLine === startLine);
    if (!region) return null;
    return { hiddenCount: region.endLine - region.startLine, endLine: region.endLine };
  }

  function applySideState(side: FoldSide, startLine: number, collapsed: boolean): void {
    const targetRef = side === 'left' ? collapsedLeft : collapsedRight;
    const next = new Set(targetRef.value);
    if (collapsed) next.add(startLine);
    else next.delete(startLine);
    targetRef.value = next;
  }

  function setFold(side: FoldSide, startLine: number, collapsed: boolean): void {
    const srcRegions = side === 'left' ? leftRegions.value : rightRegions.value;
    const region = srcRegions.find((r) => r.startLine === startLine);
    if (!region) return;
    applySideState(side, startLine, collapsed);

    if (syncFold.value) {
      const otherSide: FoldSide = side === 'left' ? 'right' : 'left';
      const targetRegions = otherSide === 'left' ? leftRegions.value : rightRegions.value;
      const partner = findMatchingFoldRegion(region, targetRegions, lineLinksRef.value, side);
      if (partner) {
        applySideState(otherSide, partner.startLine, collapsed);
      }
    }
  }

  function toggleFold(side: FoldSide, startLine: number): boolean {
    const nextCollapsed = !isCollapsed(side, startLine);
    setFold(side, startLine, nextCollapsed);
    return isCollapsed(side, startLine);
  }

  function foldAll(side?: FoldSide, maxDepth?: number): void {
    const apply = (s: FoldSide, regions: readonly FoldRegion[]) => {
      const next = new Set<number>();
      for (const r of regions) {
        if (maxDepth === undefined || r.depth <= maxDepth) {
          next.add(r.startLine);
        }
      }
      if (s === 'left') collapsedLeft.value = next;
      else collapsedRight.value = next;
    };
    if (!side || side === 'left' || syncFold.value) apply('left', leftRegions.value);
    if (!side || side === 'right' || syncFold.value) apply('right', rightRegions.value);
  }

  function unfoldAll(side?: FoldSide): void {
    if (!side || side === 'left' || syncFold.value) collapsedLeft.value = new Set();
    if (!side || side === 'right' || syncFold.value) collapsedRight.value = new Set();
  }

  function updateLines(side: FoldSide, lines: string[]): void {
    if (side === 'left') leftLinesRef.value = [...lines];
    else rightLinesRef.value = [...lines];
  }

  function setLanguage(language: string): void {
    langRef.value = language;
  }

  function setLineLinks(links: FoldLineLink[]): void {
    lineLinksRef.value = [...links];
  }

  return {
    syncFold,
    leftRegions,
    rightRegions,
    collapsedLeft,
    collapsedRight,
    leftVisibleLines,
    rightVisibleLines,
    visibleLines,
    isLineHidden,
    isCollapsed,
    getFoldedSummary,
    toggleFold,
    setFold,
    foldAll,
    unfoldAll,
    updateLines,
    setLanguage,
    setLineLinks,
  };
}
