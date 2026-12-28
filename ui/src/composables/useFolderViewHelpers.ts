import { computed, type ComputedRef, type Ref } from 'vue';
import type {
  BatchRenameItem,
  BatchRenameOptions,
  BatchRenameReport,
  FolderCompareResult,
  FolderCompareStats,
  FolderDiffStatus,
  FolderEntryNode,
  SideFileMeta,
} from '../api/types';
import { compileSafeRegex, isPotentiallyUnsafeRegex } from '../utils/safeRegex';

export type FolderFilterMode =
  | 'all'
  | 'diffs'
  | 'contentDiff'
  | 'same'
  | 'leftOrphan'
  | 'rightOrphan'
  | 'newer'
  | 'leftNewer'
  | 'rightNewer'
  | 'renamed';

export type FolderSortKey =
  | 'default'
  | 'leftName'
  | 'leftSize'
  | 'leftTime'
  | 'status'
  | 'rightName'
  | 'rightSize'
  | 'rightTime';

export type FolderSortDir = 'asc' | 'desc';

export type DateFilterPreset = 'any' | '24h' | '7d' | '30d';

export interface FolderAttrFilter {
  minSizeKb?: string | number | null;
  maxSizeKb?: string | number | null;
  datePreset?: DateFilterPreset;
  modifiedAfterMs?: number | null;
  modifiedBeforeMs?: number | null;
}

export interface NormalizedAttrBounds {
  minSizeBytes: number | null;
  maxSizeBytes: number | null;
  modifiedAfterMs: number | null;
  modifiedBeforeMs: number | null;
}

export interface FlattenFolderTreeOptions {
  filterMode: FolderFilterMode;
  searchQuery?: string;
  flattenView?: boolean;
  collapsedDirs?: ReadonlySet<string>;
  sortKey?: FolderSortKey;
  sortDir?: FolderSortDir;
  attrFilter?: FolderAttrFilter;
  nowMs?: number;
}

export const FOLDER_STATUS_ORDER: Record<FolderDiffStatus, number> = {
  diff: 0,
  leftNewer: 1,
  rightNewer: 2,
  renamed: 3,
  leftOrphan: 4,
  rightOrphan: 5,
  error: 6,
  same: 7,
};

export const DEFAULT_SYSTEM_EXCLUDES: readonly string[] = [
  '.git',
  '.DS_Store',
  'Thumbs.db',
];

const FOLDER_NAME_COLLATOR = new Intl.Collator(undefined, {
  sensitivity: 'base',
  numeric: true,
});

const WINDOWS_RESERVED_NAME_RE = /^(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\..*)?$/i;
const ILLEGAL_FILENAME_CHARS_RE = /[<>:"/\\|?*\u0000-\u001f]/;

// ---------------------------------------------------------------------------
// Batch Rename Preview Engine + Conflict Detector
// ---------------------------------------------------------------------------

/** Expands `{n}`, `{n:02}`, `{n:03}`, `{n:04}` (and general `{n:0k}`) sequence placeholders. */
export function expandBatchSeqTokens(template: string, index: number): string {
  if (!template.includes('{n')) return template;
  return template.replace(/\{n(?::0?(\d+))?\}/g, (_match, widthStr?: string) => {
    const raw = String(index);
    if (!widthStr) return raw;
    const width = Math.min(12, Math.max(1, Number.parseInt(widthStr, 10) || 1));
    return raw.padStart(width, '0');
  });
}

function escapeLiteralRegex(str: string): string {
  return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Validates a single renamed leaf filename against path traversal & OS-illegal characters. */
export function validateRenameTargetName(name: string): string | null {
  const trimmed = name.trim();
  if (!trimmed) return 'Filename cannot be empty';
  if (trimmed === '.' || trimmed === '..') return 'Reserved relative path name';
  if (ILLEGAL_FILENAME_CHARS_RE.test(name)) return 'Contains illegal filename characters';
  if (name.endsWith('.') || name.endsWith(' ')) return 'Filename cannot end with dot or space';
  if (WINDOWS_RESERVED_NAME_RE.test(trimmed)) return `Reserved device name: ${trimmed}`;
  return null;
}

/**
 * Computes the single transformed filename for a batch rename item.
 * Mirrors `crates/cleardiff-fs/src/ops.rs::compute_batch_new_name`.
 */
export function computeBatchRenameName(
  oldName: string,
  options: BatchRenameOptions,
  seqIndex: number,
  compiledRegex?: RegExp | null,
): string {
  const dotIdx = oldName.lastIndexOf('.');
  const stem = dotIdx > 0 ? oldName.slice(0, dotIdx) : oldName;
  const ext = dotIdx > 0 ? oldName.slice(dotIdx) : '';

  const replExpanded = expandBatchSeqTokens(options.replace ?? '', seqIndex);
  let base = stem;

  if (options.find) {
    if (compiledRegex) {
      base = stem.replace(compiledRegex, replExpanded);
    } else if (options.caseSensitive) {
      base = stem.split(options.find).join(replExpanded);
    } else {
      const ciRe = new RegExp(escapeLiteralRegex(options.find), 'gi');
      base = stem.replace(ciRe, () => replExpanded);
    }
  }

  const pref = expandBatchSeqTokens(options.prefix ?? '', seqIndex);
  const suff = expandBatchSeqTokens(options.suffix ?? '', seqIndex);
  let full = `${pref}${base}${suff}${ext}`;

  if (options.caseMode === 'lower') {
    full = full.toLowerCase();
  } else if (options.caseMode === 'upper') {
    full = full.toUpperCase();
  }
  return full;
}

function splitParentAndLeaf(relPath: string): { parent: string; leaf: string } {
  const norm = relPath.replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
  const idx = norm.lastIndexOf('/');
  if (idx < 0) return { parent: '', leaf: norm };
  return { parent: norm.slice(0, idx), leaf: norm.slice(idx + 1) };
}

/**
 * Pure client-side batch rename preview engine & conflict detector.
 * Supports ReDoS-safe regex validation, duplicate target detection across siblings,
 * and collision checks against untouched existing sibling names (while allowing safe swaps).
 */
export function previewBatchRename(
  relPaths: readonly string[],
  options: BatchRenameOptions,
  existingSiblingsByDir?: ReadonlyMap<string, ReadonlySet<string>> | ReadonlySet<string>,
): BatchRenameReport {
  const errors: string[] = [];
  let compiledRe: RegExp | null = null;

  if (options.find && options.useRegex) {
    const unsafeReason = isPotentiallyUnsafeRegex(options.find);
    if (unsafeReason) {
      errors.push(`Invalid regex: ${unsafeReason}`);
    } else {
      const flags = options.caseSensitive ? 'g' : 'gi';
      compiledRe = compileSafeRegex(options.find, flags);
      if (!compiledRe) {
        errors.push(`Invalid regex pattern: ${options.find}`);
      }
    }
  }

  if (errors.length > 0) {
    const items: BatchRenameItem[] = relPaths.map((relPath) => {
      const { leaf } = splitParentAndLeaf(relPath);
      return {
        relPath,
        oldName: leaf,
        newName: leaf,
        changed: false,
        conflict: errors[0],
      };
    });
    return {
      items,
      renamedCount: 0,
      conflictCount: items.length,
      dryRun: true,
      errors,
    };
  }

  const startIdx = Math.max(1, Math.floor(Number(options.startIndex) || 1));
  const items: BatchRenameItem[] = [];
  const plannedSourcesByKey = new Set<string>();
  const plannedTargetFirstIdx = new Map<string, number>();

  for (let i = 0; i < relPaths.length; i++) {
    const relPath = relPaths[i];
    const { parent, leaf } = splitParentAndLeaf(relPath);
    const newName = computeBatchRenameName(leaf, options, startIdx + i, compiledRe);
    const changed = newName !== leaf;
    let conflict: string | null = null;

    if (!leaf) {
      conflict = 'Empty source path';
    } else if (changed) {
      const validationErr = validateRenameTargetName(newName);
      if (validationErr) {
        conflict = validationErr;
      } else {
        const srcKey = `${parent}/${leaf}`.toLowerCase();
        const dstKey = `${parent}/${newName}`.toLowerCase();
        plannedSourcesByKey.add(srcKey);
        const firstIdx = plannedTargetFirstIdx.get(dstKey);
        if (firstIdx !== undefined) {
          conflict = `Duplicate target name: ${newName}`;
          if (!items[firstIdx].conflict) {
            items[firstIdx].conflict = `Duplicate target name: ${newName}`;
          }
        } else {
          plannedTargetFirstIdx.set(dstKey, i);
        }
      }
    }

    items.push({
      relPath,
      oldName: leaf,
      newName,
      changed,
      conflict,
    });
  }

  // Secondary pass: detect collisions with pre-existing untouched siblings in the same folder.
  if (existingSiblingsByDir) {
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (!item.changed || item.conflict) continue;
      const { parent, leaf } = splitParentAndLeaf(item.relPath);
      const srcKey = `${parent}/${leaf}`.toLowerCase();
      const dstKey = `${parent}/${item.newName}`.toLowerCase();
      if (srcKey === dstKey || plannedSourcesByKey.has(dstKey)) {
        // Case-only rename or swap within the selected batch is safe via two-phase staging.
        continue;
      }
      const siblings =
        existingSiblingsByDir instanceof Map
          ? existingSiblingsByDir.get(parent)
          : existingSiblingsByDir;
      if (!siblings) continue;
      const targetLower = item.newName.toLowerCase();
      let exists = false;
      for (const s of siblings) {
        if (s.toLowerCase() === targetLower) {
          exists = true;
          break;
        }
      }
      if (exists) {
        item.conflict = `Target already exists: ${item.newName}`;
      }
    }
  }

  let conflictCount = 0;
  let changedCount = 0;
  for (const item of items) {
    if (item.conflict) conflictCount++;
    else if (item.changed) changedCount++;
  }

  return {
    items,
    renamedCount: options.dryRun ? 0 : conflictCount === 0 ? changedCount : 0,
    conflictCount,
    dryRun: options.dryRun,
    errors,
  };
}

// ---------------------------------------------------------------------------
// Mask Parser & Size/Date Attribute Predicate Matcher
// ---------------------------------------------------------------------------

export function parseFolderMasks(
  raw: string,
  useDefaultExcludes = true,
): { include: string[]; exclude: string[] } {
  const include: string[] = [];
  const exclude: string[] = useDefaultExcludes ? [...DEFAULT_SYSTEM_EXCLUDES] : [];
  for (const token of raw.split(/[;,]+/)) {
    const s = token.trim();
    if (!s) continue;
    if (s.startsWith('-')) {
      const ex = s.slice(1).trim();
      if (ex && !exclude.includes(ex)) exclude.push(ex);
    } else if (!include.includes(s)) {
      include.push(s);
    }
  }
  return { include, exclude };
}

export function formatFolderMasks(
  include: readonly string[],
  exclude: readonly string[],
  useDefaultExcludes = true,
): string {
  const parts: string[] = [...include];
  for (const ex of exclude) {
    if (useDefaultExcludes && DEFAULT_SYSTEM_EXCLUDES.includes(ex)) continue;
    parts.push(`-${ex}`);
  }
  return parts.join(';');
}

export function resolveDateFilterThresholdMs(
  preset: DateFilterPreset | undefined,
  nowMs: number = Date.now(),
): number | null {
  switch (preset) {
    case '24h':
      return nowMs - 86_400_000;
    case '7d':
      return nowMs - 7 * 86_400_000;
    case '30d':
      return nowMs - 30 * 86_400_000;
    default:
      return null;
  }
}

export function hasActiveAttrFilter(filter: FolderAttrFilter | undefined): boolean {
  if (!filter) return false;
  const minRaw = filter.minSizeKb != null ? String(filter.minSizeKb).trim() : '';
  const maxRaw = filter.maxSizeKb != null ? String(filter.maxSizeKb).trim() : '';
  return (
    minRaw !== '' ||
    maxRaw !== '' ||
    (filter.datePreset !== undefined && filter.datePreset !== 'any') ||
    filter.modifiedAfterMs != null ||
    filter.modifiedBeforeMs != null
  );
}

export function normalizeAttrFilterBounds(
  filter: FolderAttrFilter | undefined,
  nowMs: number = Date.now(),
): NormalizedAttrBounds {
  if (!filter) {
    return {
      minSizeBytes: null,
      maxSizeBytes: null,
      modifiedAfterMs: null,
      modifiedBeforeMs: null,
    };
  }
  const parseKb = (raw: string | number | null | undefined): number | null => {
    if (raw === null || raw === undefined) return null;
    const text = String(raw).trim();
    if (!text) return null;
    const num = Number(text);
    if (!Number.isFinite(num) || num < 0) return null;
    return Math.round(num * 1024);
  };
  const presetAfter = resolveDateFilterThresholdMs(filter.datePreset, nowMs);
  const modifiedAfterMs =
    filter.modifiedAfterMs != null ? filter.modifiedAfterMs : presetAfter;
  return {
    minSizeBytes: parseKb(filter.minSizeKb),
    maxSizeBytes: parseKb(filter.maxSizeKb),
    modifiedAfterMs,
    modifiedBeforeMs: filter.modifiedBeforeMs ?? null,
  };
}

export function matchesSideAttrPredicate(
  meta: SideFileMeta | null | undefined,
  bounds: NormalizedAttrBounds,
): boolean {
  if (!meta || meta.isDir) return false;
  if (bounds.minSizeBytes !== null && meta.size < bounds.minSizeBytes) return false;
  if (bounds.maxSizeBytes !== null && meta.size > bounds.maxSizeBytes) return false;
  if (bounds.modifiedAfterMs !== null && meta.modifiedMs < bounds.modifiedAfterMs) return false;
  if (bounds.modifiedBeforeMs !== null && meta.modifiedMs > bounds.modifiedBeforeMs) return false;
  return true;
}

/**
 * Matches a folder file entry against size (min/max KB) and modification date bounds.
 * An entry passes if at least one existing file side satisfies all active bounds.
 */
export function matchesFolderAttrFilter(
  entry: FolderEntryNode,
  filter: FolderAttrFilter | undefined,
  nowMs: number = Date.now(),
): boolean {
  if (!hasActiveAttrFilter(filter)) return true;
  if (isPureDirEntry(entry)) return false;
  const bounds = normalizeAttrFilterBounds(filter, nowMs);
  if (entry.left && !entry.left.isDir && matchesSideAttrPredicate(entry.left, bounds)) {
    return true;
  }
  if (entry.right && !entry.right.isDir && matchesSideAttrPredicate(entry.right, bounds)) {
    return true;
  }
  return false;
}

// ---------------------------------------------------------------------------
// Folder Entry Predicates & Stats Aggregator
// ---------------------------------------------------------------------------

export function isPureDirEntry(entry: FolderEntryNode): boolean {
  return (
    entry.isDir &&
    (entry.left ? entry.left.isDir : true) &&
    (entry.right ? entry.right.isDir : true)
  );
}

export function isEntryContentDiff(entry: FolderEntryNode): boolean {
  if (entry.contentDiff) return true;
  if (entry.status === 'diff') return true;
  if (
    (entry.status === 'leftNewer' || entry.status === 'rightNewer') &&
    entry.left &&
    entry.right &&
    !entry.left.isDir &&
    !entry.right.isDir &&
    entry.left.size !== entry.right.size
  ) {
    return true;
  }
  return false;
}

export function isEntrySizeDifferent(entry: FolderEntryNode): boolean {
  return Boolean(
    entry.left &&
      entry.right &&
      !entry.left.isDir &&
      !entry.right.isDir &&
      entry.left.size !== entry.right.size,
  );
}

export function computeContentDiffCount(
  result: Pick<FolderCompareResult, 'entries' | 'stats'> | null,
): number {
  if (!result) return 0;
  if (typeof result.stats.contentDiffFiles === 'number') {
    return result.stats.contentDiffFiles;
  }
  let count = 0;
  for (const entry of result.entries) {
    if (!isPureDirEntry(entry) && isEntryContentDiff(entry)) count++;
  }
  return count;
}

/** Aggregates complete folder comparison statistics directly from an entry list. */
export function aggregateFolderStats(
  entries: readonly FolderEntryNode[],
  elapsedMs = 0,
): FolderCompareStats {
  let totalItems = 0;
  let sameFiles = 0;
  let diffFiles = 0;
  let contentDiffFiles = 0;
  let leftNewerFiles = 0;
  let rightNewerFiles = 0;
  let leftOrphanFiles = 0;
  let rightOrphanFiles = 0;
  let renamedFiles = 0;
  let totalLeftBytes = 0;
  let totalRightBytes = 0;

  for (const entry of entries) {
    if (isPureDirEntry(entry)) continue;
    totalItems++;
    if (entry.left && !entry.left.isDir) totalLeftBytes += entry.left.size;
    if (entry.right && !entry.right.isDir) totalRightBytes += entry.right.size;

    if (isEntryContentDiff(entry)) contentDiffFiles++;

    switch (entry.status) {
      case 'same':
        sameFiles++;
        break;
      case 'diff':
        diffFiles++;
        break;
      case 'leftNewer':
        leftNewerFiles++;
        break;
      case 'rightNewer':
        rightNewerFiles++;
        break;
      case 'leftOrphan':
        leftOrphanFiles++;
        break;
      case 'rightOrphan':
        rightOrphanFiles++;
        break;
      case 'renamed':
        renamedFiles++;
        break;
      case 'error':
      default:
        diffFiles++;
        break;
    }
  }

  return {
    totalItems,
    sameFiles,
    diffFiles,
    contentDiffFiles,
    leftNewerFiles,
    rightNewerFiles,
    leftOrphanFiles,
    rightOrphanFiles,
    renamedFiles,
    totalLeftBytes,
    totalRightBytes,
    elapsedMs,
  };
}

/** Deduplicates nested selections so selecting both a folder and its children only acts once. */
export function dedupeTopLevelEntries(
  entries: readonly FolderEntryNode[],
): FolderEntryNode[] {
  const dirPrefixes = entries.filter((e) => e.isDir).map((e) => `${e.relPath}/`);
  if (dirPrefixes.length === 0) return [...entries];
  return entries.filter((e) => !dirPrefixes.some((p) => e.relPath.startsWith(p)));
}

// ---------------------------------------------------------------------------
// Visible-Tree Filtering, Sorting & Flattening
// ---------------------------------------------------------------------------

export function matchesFolderLeafFilter(
  entry: FolderEntryNode,
  filterMode: FolderFilterMode,
): boolean {
  switch (filterMode) {
    case 'all':
      return true;
    case 'diffs':
      return entry.status !== 'same';
    case 'contentDiff':
      return isEntryContentDiff(entry);
    case 'same':
      return entry.status === 'same';
    case 'leftOrphan':
      return entry.status === 'leftOrphan';
    case 'rightOrphan':
      return entry.status === 'rightOrphan';
    case 'newer':
      return (
        entry.status === 'leftNewer' ||
        entry.status === 'rightNewer' ||
        entry.status === 'diff'
      );
    case 'leftNewer':
      return entry.status === 'leftNewer';
    case 'rightNewer':
      return entry.status === 'rightNewer';
    case 'renamed':
      return entry.status === 'renamed';
    default:
      return true;
  }
}

export function matchesFolderSearchQuery(
  entry: FolderEntryNode,
  queryLower: string,
): boolean {
  if (!queryLower) return true;
  return (
    entry.relPath.toLowerCase().includes(queryLower) ||
    entry.name.toLowerCase().includes(queryLower) ||
    Boolean(entry.pairedRelPath && entry.pairedRelPath.toLowerCase().includes(queryLower))
  );
}

function compareNullableNumber(
  a: number | null,
  b: number | null,
  dir: FolderSortDir,
): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return dir === 'asc' ? a - b : b - a;
}

function compareNullableString(
  a: string | null,
  b: string | null,
  dir: FolderSortDir,
): number {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  const cmp = FOLDER_NAME_COLLATOR.compare(a, b);
  return dir === 'asc' ? cmp : -cmp;
}

export function compareFolderEntries(
  a: FolderEntryNode,
  b: FolderEntryNode,
  sortKey: FolderSortKey,
  sortDir: FolderSortDir,
  flattenView = false,
): number {
  let diff = 0;
  switch (sortKey) {
    case 'leftName':
      diff = compareNullableString(
        a.left ? (flattenView ? a.relPath : a.name) : null,
        b.left ? (flattenView ? b.relPath : b.name) : null,
        sortDir,
      );
      break;
    case 'rightName':
      diff = compareNullableString(
        a.right ? (flattenView ? a.relPath : a.name) : null,
        b.right ? (flattenView ? b.relPath : b.name) : null,
        sortDir,
      );
      break;
    case 'leftSize':
      diff = compareNullableNumber(
        a.left && !a.left.isDir ? a.left.size : null,
        b.left && !b.left.isDir ? b.left.size : null,
        sortDir,
      );
      break;
    case 'rightSize':
      diff = compareNullableNumber(
        a.right && !a.right.isDir ? a.right.size : null,
        b.right && !b.right.isDir ? b.right.size : null,
        sortDir,
      );
      break;
    case 'leftTime':
      diff = compareNullableNumber(
        a.left && !a.left.isDir ? a.left.modifiedMs : null,
        b.left && !b.left.isDir ? b.left.modifiedMs : null,
        sortDir,
      );
      break;
    case 'rightTime':
      diff = compareNullableNumber(
        a.right && !a.right.isDir ? a.right.modifiedMs : null,
        b.right && !b.right.isDir ? b.right.modifiedMs : null,
        sortDir,
      );
      break;
    case 'status': {
      const sa = FOLDER_STATUS_ORDER[a.status] ?? 99;
      const sb = FOLDER_STATUS_ORDER[b.status] ?? 99;
      diff = sortDir === 'asc' ? sa - sb : sb - sa;
      break;
    }
    case 'default':
    default:
      return 0;
  }
  if (diff !== 0) return diff;
  return FOLDER_NAME_COLLATOR.compare(a.relPath, b.relPath);
}

export function sortFolderTreeEntries(
  entries: readonly FolderEntryNode[],
  cmp: (a: FolderEntryNode, b: FolderEntryNode) => number,
): FolderEntryNode[] {
  const present = new Set(entries.map((e) => e.relPath));
  const childrenByParent = new Map<string, FolderEntryNode[]>();

  for (const e of entries) {
    const parentKey = e.parentRel && present.has(e.parentRel) ? e.parentRel : '';
    const list = childrenByParent.get(parentKey);
    if (list) list.push(e);
    else childrenByParent.set(parentKey, [e]);
  }

  for (const list of childrenByParent.values()) {
    list.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      return cmp(a, b);
    });
  }

  const ordered: FolderEntryNode[] = [];
  const visit = (parentKey: string) => {
    const list = childrenByParent.get(parentKey);
    if (!list) return;
    for (const item of list) {
      ordered.push(item);
      if (item.isDir) visit(item.relPath);
    }
  };
  visit('');
  return ordered;
}

export function buildMatchedFileEntries(
  entries: readonly FolderEntryNode[],
  filterMode: FolderFilterMode,
  searchQuery: string,
  attrFilter?: FolderAttrFilter,
  nowMs?: number,
): FolderEntryNode[] {
  const q = searchQuery.trim().toLowerCase();
  const useAttr = hasActiveAttrFilter(attrFilter);
  return entries.filter((entry) => {
    if (isPureDirEntry(entry)) return false;
    if (!matchesFolderLeafFilter(entry, filterMode)) return false;
    if (!matchesFolderSearchQuery(entry, q)) return false;
    if (useAttr && !matchesFolderAttrFilter(entry, attrFilter, nowMs)) return false;
    return true;
  });
}

function isHiddenByCollapsedAncestor(
  entry: FolderEntryNode,
  collapsed: ReadonlySet<string>,
): boolean {
  if (collapsed.size === 0) return false;
  let parent = entry.parentRel;
  while (parent) {
    if (collapsed.has(parent)) return true;
    const idx = parent.lastIndexOf('/');
    parent = idx >= 0 ? parent.slice(0, idx) : '';
  }
  return false;
}

/**
 * Produces the final ordered list of visible folder/file rows given filter mode, search query,
 * size/date attribute filters, collapsed directory set, flatten mode, and sort configuration.
 */
export function flattenVisibleFolderTree(
  entries: readonly FolderEntryNode[],
  options: FlattenFolderTreeOptions,
): FolderEntryNode[] {
  const {
    filterMode,
    searchQuery = '',
    flattenView = false,
    collapsedDirs = new Set<string>(),
    sortKey = 'default',
    sortDir = 'asc',
    attrFilter,
    nowMs,
  } = options;

  const q = searchQuery.trim().toLowerCase();
  const useAttr = hasActiveAttrFilter(attrFilter);
  const cmp = (a: FolderEntryNode, b: FolderEntryNode) =>
    compareFolderEntries(a, b, sortKey, sortDir, flattenView);

  if (flattenView) {
    const flat = buildMatchedFileEntries(entries, filterMode, q, attrFilter, nowMs);
    return sortKey === 'default' ? flat : [...flat].sort(cmp);
  }

  let filtered: FolderEntryNode[];
  if (filterMode === 'all' && !q && !useAttr) {
    filtered = entries.filter((e) => !isHiddenByCollapsedAncestor(e, collapsedDirs));
  } else {
    const includedRels = new Set<string>();
    const addWithAncestors = (e: FolderEntryNode) => {
      includedRels.add(e.relPath);
      let p = e.parentRel;
      while (p) {
        includedRels.add(p);
        const idx = p.lastIndexOf('/');
        p = idx >= 0 ? p.slice(0, idx) : '';
      }
    };

    for (const entry of entries) {
      if (isPureDirEntry(entry)) {
        if (!useAttr) {
          const matchesDirStatus =
            (filterMode === 'leftOrphan' && entry.status === 'leftOrphan') ||
            (filterMode === 'rightOrphan' && entry.status === 'rightOrphan') ||
            (filterMode === 'all' &&
              q.length > 0 &&
              (entry.relPath.toLowerCase().includes(q) || entry.name.toLowerCase().includes(q)));
          if (matchesDirStatus && matchesFolderSearchQuery(entry, q)) {
            addWithAncestors(entry);
          }
        }
        continue;
      }
      if (!matchesFolderLeafFilter(entry, filterMode)) continue;
      if (!matchesFolderSearchQuery(entry, q)) continue;
      if (useAttr && !matchesFolderAttrFilter(entry, attrFilter, nowMs)) continue;
      addWithAncestors(entry);
    }

    filtered = entries.filter((e) => {
      if (!includedRels.has(e.relPath)) return false;
      if (q) return true;
      return !isHiddenByCollapsedAncestor(e, collapsedDirs);
    });
  }

  if (sortKey === 'default') return filtered;
  return sortFolderTreeEntries(filtered, cmp);
}

/** Computes the collapsed-directory set that leaves only branches with diffs expanded. */
export function computeCollapsedDirsForDiffsOnly(
  entries: readonly FolderEntryNode[],
): { collapsedDirs: Set<string>; expandedCount: number } {
  const allDirs = new Set<string>();
  const keepOpen = new Set<string>();
  for (const e of entries) {
    if (e.isDir) allDirs.add(e.relPath);
    if (!isPureDirEntry(e) && e.status !== 'same') {
      let p = e.parentRel;
      while (p) {
        keepOpen.add(p);
        const idx = p.lastIndexOf('/');
        p = idx >= 0 ? p.slice(0, idx) : '';
      }
    }
  }
  for (const open of keepOpen) {
    allDirs.delete(open);
  }
  return { collapsedDirs: allDirs, expandedCount: keepOpen.size };
}

// ---------------------------------------------------------------------------
// Vue 3 Reactive Composable Wrapper (ready for FolderCompareView.vue wiring)
// ---------------------------------------------------------------------------

export interface UseFolderViewHelpersParams {
  entries: Ref<readonly FolderEntryNode[]>;
  filterMode: Ref<FolderFilterMode>;
  searchQuery: Ref<string>;
  flattenView: Ref<boolean>;
  collapsedDirs: Ref<ReadonlySet<string>>;
  sortKey: Ref<FolderSortKey>;
  sortDir: Ref<FolderSortDir>;
  attrFilter?: Ref<FolderAttrFilter>;
}

export interface UseFolderViewHelpersReturn {
  hasAttrFilter: ComputedRef<boolean>;
  matchedFileEntries: ComputedRef<FolderEntryNode[]>;
  visibleEntries: ComputedRef<FolderEntryNode[]>;
  aggregatedStats: ComputedRef<FolderCompareStats>;
  contentDiffCount: ComputedRef<number>;
  previewRename: typeof previewBatchRename;
  matchesAttrFilter: typeof matchesFolderAttrFilter;
}

export function useFolderViewHelpers(
  params: UseFolderViewHelpersParams,
): UseFolderViewHelpersReturn {
  const hasAttrFilter = computed<boolean>(() =>
    hasActiveAttrFilter(params.attrFilter?.value),
  );

  const matchedFileEntries = computed<FolderEntryNode[]>(() =>
    buildMatchedFileEntries(
      params.entries.value,
      params.filterMode.value,
      params.searchQuery.value,
      params.attrFilter?.value,
    ),
  );

  const visibleEntries = computed<FolderEntryNode[]>(() =>
    flattenVisibleFolderTree(params.entries.value, {
      filterMode: params.filterMode.value,
      searchQuery: params.searchQuery.value,
      flattenView: params.flattenView.value,
      collapsedDirs: params.collapsedDirs.value,
      sortKey: params.sortKey.value,
      sortDir: params.sortDir.value,
      attrFilter: params.attrFilter?.value,
    }),
  );

  const aggregatedStats = computed<FolderCompareStats>(() =>
    aggregateFolderStats(params.entries.value),
  );

  const contentDiffCount = computed<number>(
    () => aggregatedStats.value.contentDiffFiles ?? 0,
  );

  return {
    hasAttrFilter,
    matchedFileEntries,
    visibleEntries,
    aggregatedStats,
    contentDiffCount,
    previewRename: previewBatchRename,
    matchesAttrFilter: matchesFolderAttrFilter,
  };
}
