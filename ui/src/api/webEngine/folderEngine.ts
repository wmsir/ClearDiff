import type {
  BatchRenameItem,
  BatchRenameOptions,
  BatchRenameReport,
  CopyToFolderReport,
  DuplicateGroup,
  FolderCompareOptions,
  FolderCompareResult,
  FolderDiffStatus,
  FolderEntryNode,
  FolderMergeAction,
  FolderMergeEntry,
  FolderMergePlan,
  FolderMergeReport,
  FolderMergeStats,
  FolderMergeStatus,
  SyncActionItem,
  SyncActionKind,
  SyncExecutionReport,
  SyncPlan,
  SyncPreset,
  TextDiffOptions,
} from '../types';
import { tr as trWeb } from '../../i18n';
import { documentKindFromPath, extractDocumentFromBytes } from '../../utils/documentText';
import { compileSafeRegex, matchGlobLinear } from '../../utils/safeRegex';
import {
  computeCrc32Web,
  isSnapshotPathWeb,
  isSupportedArchivePathWeb,
  loadArchiveIndexWeb,
  loadFolderSnapshotWeb,
  readAnyBytesWeb,
  readArchiveEntryBytesWeb,
  SNAPSHOT_FORMAT_WEB,
  SNAPSHOT_VERSION_WEB,
  type FolderSnapshotEntryWeb,
  type FolderSnapshotWeb,
} from './archiveXlsx';
import {
  canSliceReadWeb,
  createAbortError,
  DEMO_FILES,
  DEMO_MTIMES,
  decUtf8,
  encUtf8,
  ensureDemoSeeded,
  getHarmonyBridge,
  harmonyIsScanCancelled,
  harmonyMoveToTrash,
  isNativeFsPath,
  LARGE_FILE_THRESHOLD_BYTES,
  registerScanJobWeb,
  SLICE_CHUNK_BYTES,
  statFileWeb,
} from './bridgeDemo';
import {
  compareFilesChunkedWeb,
  computeMd5HexWeb,
  copyPathWeb,
  createDirPathWeb,
  decodeTextWithEncoding,
  deletePathWeb,
  FINGERPRINT_THRESHOLD_BYTES,
  hashFileStreamingWeb,
  isProbablyBinary,
  openByteSourceWeb,
  quickFingerprintFileWeb,
  readRawBytesWeb,
  readTextFileWeb,
  renamePathWeb,
  sha256BytesWeb,
  StreamingSha256,
  writeRawBytesWeb,
} from './encodingBinary';
import {
  escapeHtmlWeb,
  formatBytesCompactWeb,
  pickLocaleStrings,
  resolveReportLocaleWeb,
  type ReportLocaleCode,
} from './reportHtmlUtil';
import { diffTextsWeb, mergeThreeWayWeb } from './textDiffAlgo';

// ---------- Folder Compare & Sync (Demo + HarmonyOS FS + Archives + .cdsnap) ----------

interface WebFsItem {
  relPath: string;
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
  isArchiveEntry?: boolean;
  isSnapshotEntry?: boolean;
  crc32?: number | null;
  sha256?: string | null;
}

function isFolderVirtualSourceWeb(path: string): boolean {
  return isSupportedArchivePathWeb(path) || isSnapshotPathWeb(path);
}

async function readFolderEntryBytesWeb(fullPath: string): Promise<Uint8Array> {
  return readAnyBytesWeb(fullPath);
}

function raceAbortWeb<T>(p: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return p;
  if (signal.aborted) return Promise.reject(createAbortError());
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(createAbortError());
    signal.addEventListener('abort', onAbort, { once: true });
    p.then(
      (v) => {
        signal.removeEventListener('abort', onAbort);
        resolve(v);
      },
      (e) => {
        signal.removeEventListener('abort', onAbort);
        reject(e);
      },
    );
  });
}

interface WebFolderScanResult {
  entries: Map<string, WebFsItem>;
  truncated: boolean;
}

async function scanFolderWeb(root: string, signal?: AbortSignal): Promise<WebFolderScanResult> {
  ensureDemoSeeded();
  if (signal?.aborted || harmonyIsScanCancelled()) throw createAbortError();
  const map = new Map<string, WebFsItem>();
  let truncated = false;
  if (isSnapshotPathWeb(root)) {
    const snap = await raceAbortWeb(loadFolderSnapshotWeb(root), signal);
    let n = 0;
    for (const entry of snap.entries) {
      if ((++n & 2047) === 0 && (signal?.aborted || harmonyIsScanCancelled())) {
        throw createAbortError();
      }
      const parts = entry.relPath.split('/');
      for (let i = 1; i < parts.length; i++) {
        const dirRel = parts.slice(0, i).join('/');
        if (!map.has(dirRel)) {
          map.set(dirRel, {
            relPath: dirRel,
            fullPath: `${root}!/${dirRel}`,
            size: 0,
            modifiedMs: entry.modifiedMs,
            isDir: true,
            isArchiveEntry: true,
            isSnapshotEntry: true,
            crc32: null,
            sha256: null,
          });
        }
      }
      map.set(entry.relPath, {
        relPath: entry.relPath,
        fullPath: `${root}!/${entry.relPath}`,
        size: entry.isDir ? 0 : entry.size,
        modifiedMs: entry.modifiedMs,
        isDir: entry.isDir,
        isArchiveEntry: true,
        isSnapshotEntry: true,
        crc32: entry.isDir ? null : (entry.crc32 ?? null),
        sha256: entry.isDir ? null : (entry.sha256 ?? null),
      });
    }
    return { entries: map, truncated };
  }
  if (isSupportedArchivePathWeb(root)) {
    const archive = await raceAbortWeb(loadArchiveIndexWeb(root), signal);
    let n = 0;
    for (const entry of archive.entries) {
      if ((++n & 2047) === 0 && (signal?.aborted || harmonyIsScanCancelled())) {
        throw createAbortError();
      }
      const parts = entry.relPath.split('/');
      for (let i = 1; i < parts.length; i++) {
        const dirRel = parts.slice(0, i).join('/');
        if (!map.has(dirRel)) {
          map.set(dirRel, {
            relPath: dirRel,
            fullPath: `${root}!/${dirRel}`,
            size: 0,
            modifiedMs: entry.modifiedMs,
            isDir: true,
            isArchiveEntry: true,
            crc32: null,
          });
        }
      }
      map.set(entry.relPath, {
        relPath: entry.relPath,
        fullPath: `${root}!/${entry.relPath}`,
        size: entry.size,
        modifiedMs: entry.modifiedMs,
        isDir: entry.isDir,
        isArchiveEntry: true,
        crc32: entry.isDir ? null : entry.crc32,
      });
    }
    return { entries: map, truncated };
  }
  if (root.startsWith('demo://')) {
    const prefix = root.endsWith('/') ? root : `${root}/`;
    for (const [fullPath, bytes] of DEMO_FILES.entries()) {
      if (!fullPath.startsWith(prefix)) continue;
      const rel = fullPath.slice(prefix.length);
      const parts = rel.split('/');
      for (let i = 1; i < parts.length; i++) {
        const dirRel = parts.slice(0, i).join('/');
        if (!map.has(dirRel)) {
          map.set(dirRel, {
            relPath: dirRel,
            fullPath: `${prefix}${dirRel}`,
            size: 0,
            modifiedMs: 0,
            isDir: true,
          });
        }
      }
      map.set(rel, {
        relPath: rel,
        fullPath,
        size: bytes.length,
        modifiedMs: DEMO_MTIMES.get(fullPath) ?? Date.now(),
        isDir: false,
      });
    }
    return { entries: map, truncated };
  }

  const harmony = getHarmonyBridge();
  if (harmony) {
    // The native listing walks the whole tree in one call; race it against the abort signal
    const raw = await raceAbortWeb(harmony.listDirectoryJson(root), signal);
    if (signal?.aborted) throw createAbortError();
    const parsed = JSON.parse(raw || '[]') as
      | WebFsItem[]
      | { entries?: WebFsItem[]; truncated?: boolean };
    let list: WebFsItem[];
    if (Array.isArray(parsed)) {
      list = parsed;
    } else if (parsed && typeof parsed === 'object' && Array.isArray(parsed.entries)) {
      list = parsed.entries;
      if (parsed.truncated) truncated = true;
    } else {
      list = [];
    }
    for (const item of list) {
      map.set(item.relPath, item);
    }
  }
  return { entries: map, truncated };
}

interface CompiledMask {
  hasSlash: boolean;
  pattern: string;
}

function compileMaskList(masks: string[]): CompiledMask[] {
  const out: CompiledMask[] = [];
  for (const raw of masks) {
    const m = raw.trim().replace(/\\/g, '/');
    if (!m) continue;
    out.push({ hasSlash: m.includes('/'), pattern: m });
  }
  return out;
}

function matchesCompiledMasks(relPath: string, name: string, masks: CompiledMask[]): boolean {
  let segs: string[] | null = null;
  for (const cm of masks) {
    if (cm.hasSlash) {
      if (matchGlobLinear(cm.pattern, relPath)) return true;
    } else {
      if (matchGlobLinear(cm.pattern, name)) return true;
      if (!segs) segs = relPath.split('/');
      if (segs.some((s) => matchGlobLinear(cm.pattern, s))) return true;
    }
  }
  return false;
}

export interface AlignmentOverrideRuleWeb {
  leftPattern: string;
  rightPattern: string;
  enabled: boolean;
}

export interface ManualAlignmentPairWeb {
  leftRel: string;
  rightRel: string;
}

export type ArchiveCompareModeWeb = 'expand' | 'binary' | 'documentText';

export interface FolderCompareOptionsWeb extends FolderCompareOptions {
  alignmentOverrides?: AlignmentOverrideRuleWeb[];
  manualAlignments?: ManualAlignmentPairWeb[];
  normalizeUnicodeFilenames?: boolean;
  ignoreFolderStructure?: boolean;
  contentIncludeKeyword?: string | null;
  contentExcludeKeyword?: string | null;
  contentKeywordCaseSensitive?: boolean;
  archiveCompareMode?: ArchiveCompareModeWeb;
  ignoredRelPaths?: string[];
  ignoreDstOneHour?: boolean;
  timezoneOffsetHours?: number;
  respectGitignore?: boolean;
}

/**
 * Computes the effective timestamp delta in milliseconds (`adjustedLeft - right`),
 * honoring `timezoneOffsetHours` (clamped to `-24..=24`), `timestampToleranceSecs`,
 * and `ignoreDstOneHour` (±3600s DST shift treated as equal within tolerance).
 * Returns `0` when timestamps are considered equal, `> 0` when left is newer, `< 0` when right is newer.
 */
export function effectiveTimestampDiffMsWeb(
  leftMs: number,
  rightMs: number,
  opts: {
    timestampToleranceSecs?: number;
    ignoreDstOneHour?: boolean;
    timezoneOffsetHours?: number;
  },
): number {
  const tzHours = Math.max(-24, Math.min(24, Math.trunc(Number(opts.timezoneOffsetHours) || 0)));
  const tolMs = Math.max(0, Number(opts.timestampToleranceSecs ?? 2)) * 1000;
  const adjustedLeft = leftMs + tzHours * 3_600_000;
  const diffMs = adjustedLeft - rightMs;
  if (Math.abs(diffMs) <= tolMs) return 0;
  if (opts.ignoreDstOneHour && Math.abs(Math.abs(diffMs) - 3_600_000) <= tolMs) {
    return 0;
  }
  return diffMs;
}

export interface FolderEntryNodeWeb extends FolderEntryNode {
  alignedRightRelPath?: string | null;
  manuallyAligned?: boolean;
  manuallyIgnored?: boolean;
  duplicateNameGroup?: string | null;
}

const MAX_CONTENT_KEYWORD_BYTES = 4 * 1024 * 1024;

function cleanRelKey(raw: string, normalizeUnicode: boolean): string {
  const cleaned = raw.trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
  return normalizeUnicode ? cleaned.normalize('NFC') : cleaned;
}

/**
 * Linear-time glob matcher returning wildcard captures (`*` and `?`) and rewriting
 * them into `rightPattern` without regex catastrophic backtracking.
 */
function matchGlobCaptures(pattern: string, text: string): string[] | null {
  const tokens: Array<{ kind: 'lit'; text: string } | { kind: 'star' } | { kind: 'qmark' }> = [];
  let lit = '';
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === '*' || ch === '?') {
      if (lit) {
        tokens.push({ kind: 'lit', text: lit });
        lit = '';
      }
      if (ch === '*') {
        if (tokens.length === 0 || tokens[tokens.length - 1].kind !== 'star') {
          tokens.push({ kind: 'star' });
        }
      } else {
        tokens.push({ kind: 'qmark' });
      }
    } else {
      lit += ch;
    }
  }
  if (lit) tokens.push({ kind: 'lit', text: lit });

  const memo = new Set<number>();
  const captures: string[] = [];

  const dfs = (ti: number, si: number): boolean => {
    if (ti === tokens.length) return si === text.length;
    const state = ti * (text.length + 1) + si;
    if (memo.has(state)) return false;
    const tok = tokens[ti];
    if (tok.kind === 'lit') {
      if (text.startsWith(tok.text, si)) {
        if (dfs(ti + 1, si + tok.text.length)) return true;
      }
      memo.add(state);
      return false;
    }
    if (tok.kind === 'qmark') {
      if (si < text.length) {
        captures.push(text[si]);
        if (dfs(ti + 1, si + 1)) return true;
        captures.pop();
      }
      memo.add(state);
      return false;
    }
    // Star wildcard: try shortest-to-longest captures cleanly
    for (let end = si; end <= text.length; end++) {
      captures.push(text.slice(si, end));
      if (dfs(ti + 1, end)) return true;
      captures.pop();
    }
    memo.add(state);
    return false;
  };

  return dfs(0, 0) ? captures : null;
}

function applyAlignmentOverrideRule(
  relPath: string,
  rule: AlignmentOverrideRuleWeb,
  normalizeUnicode: boolean,
): string | null {
  if (!rule || rule.enabled === false) return null;
  const leftPat = cleanRelKey(rule.leftPattern || '', normalizeUnicode);
  const rightPat = cleanRelKey(rule.rightPattern || '', normalizeUnicode);
  if (!leftPat || !rightPat) return null;

  const hasSlash = leftPat.includes('/') || rightPat.includes('/');
  const slashIdx = relPath.lastIndexOf('/');
  const parent = slashIdx >= 0 ? relPath.slice(0, slashIdx) : '';
  const target = hasSlash ? relPath : slashIdx >= 0 ? relPath.slice(slashIdx + 1) : relPath;

  const caps = matchGlobCaptures(leftPat, target);
  if (!caps) return null;

  let capIdx = 0;
  let rewritten = '';
  for (let i = 0; i < rightPat.length; i++) {
    const ch = rightPat[i];
    if ((ch === '*' || ch === '?') && capIdx < caps.length) {
      rewritten += caps[capIdx++];
    } else {
      rewritten += ch;
    }
  }
  const full = hasSlash ? rewritten : parent ? `${parent}/${rewritten}` : rewritten;
  return cleanRelKey(full, normalizeUnicode);
}

export interface FolderCompareRunHooks {
  signal?: AbortSignal;
  jobId?: string;
  onProgress?: (done: number, total: number, currentRel: string) => void;
  /** Optional: fired after each side's folder scan finishes (scanned = item count of that side, rootsDone = 1|2) */
  onScanProgress?: (scanned: number, root: string, rootsDone: number) => void;
}


export async function compareFoldersWeb(
  leftRoot: string,
  rightRoot: string,
  opts: FolderCompareOptionsWeb,
  hooks?: FolderCompareRunHooks,
): Promise<FolderCompareResult> {
  const t0 = performance.now();
  const job = registerScanJobWeb(hooks?.jobId, hooks?.signal);
  const signal = job.signal;
  try {
  if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();
  let rootsDone = 0;
  const scanSide = async (root: string): Promise<WebFolderScanResult> => {
    const res = await scanFolderWeb(root, signal);
    rootsDone++;
    try {
      hooks?.onScanProgress?.(res.entries.size, root, rootsDone);
    } catch {
      // ignore consumer callback errors
    }
    return res;
  };
  const [lScan, rScan] = await Promise.all([scanSide(leftRoot), scanSide(rightRoot)]);
  const lmRaw = lScan.entries;
  const rmRaw = rScan.entries;
  const truncated = Boolean(lScan.truncated || rScan.truncated);
  if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();

  const normalizeUnicode = opts.normalizeUnicodeFilenames !== false;
  const ignoreFolderStructure = Boolean(opts.ignoreFolderStructure);
  const archiveCompareMode: ArchiveCompareModeWeb = opts.archiveCompareMode ?? 'expand';
  const enabledOverrides = (opts.alignmentOverrides ?? []).filter((r) => r && r.enabled !== false);
  const ignoredRelSet = new Set<string>(
    (opts.ignoredRelPaths ?? []).map((p) => cleanRelKey(p, normalizeUnicode)).filter(Boolean),
  );

  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);

  const passesFilters = (rel: string, isDir: boolean): boolean => {
    const parts = rel.split('/');
    const depth = parts.length - 1;
    if (opts.maxDepth != null && depth >= opts.maxDepth) return false;
    const name = parts[parts.length - 1];
    if (excludeMasks.length > 0 && matchesCompiledMasks(rel, name, excludeMasks)) return false;
    if (!isDir && includeMasks.length > 0 && !matchesCompiledMasks(rel, name, includeMasks)) return false;
    return true;
  };

  interface FilteredItem {
    rel: string;
    name: string;
    parentRel: string;
    depth: number;
    isDir: boolean;
    l?: WebFsItem;
    r?: WebFsItem;
    alignedRightRelPath?: string | null;
    manuallyAligned?: boolean;
    duplicateNameGroup?: string | null;
    sameContent?: boolean;
    unreadable?: boolean;
    detail?: string | null;
  }

  // Build NFC-aware lookup maps preserving true filesystem paths on WebFsItem
  const lm = new Map<string, WebFsItem>();
  for (const [rawRel, item] of lmRaw.entries()) {
    const norm = cleanRelKey(rawRel, normalizeUnicode);
    if (!lm.has(norm)) lm.set(norm, item);
  }
  const rm = new Map<string, WebFsItem>();
  for (const [rawRel, item] of rmRaw.entries()) {
    const norm = cleanRelKey(rawRel, normalizeUnicode);
    if (!rm.has(norm)) rm.set(norm, item);
  }

  // Optional `.gitignore` filtering per side (root and nested `.gitignore` files)
  if (opts.respectGitignore) {
    const filterMapWithGitIgnore = async (sideMap: Map<string, WebFsItem>): Promise<void> => {
      const matcher = createGitIgnoreMatcherWeb('');
      const gitignoreEntries: Array<{ baseRel: string; fullPath: string }> = [];
      for (const [rel, item] of sideMap.entries()) {
        if (item.isDir) continue;
        if (rel === '.gitignore') {
          gitignoreEntries.push({ baseRel: '', fullPath: item.fullPath });
        } else if (rel.endsWith('/.gitignore')) {
          gitignoreEntries.push({ baseRel: rel.slice(0, -'/.gitignore'.length), fullPath: item.fullPath });
        }
      }
      gitignoreEntries.sort((a, b) => a.baseRel.length - b.baseRel.length || a.baseRel.localeCompare(b.baseRel));
      for (const gi of gitignoreEntries) {
        try {
          const bytes = await readFolderEntryBytesWeb(gi.fullPath);
          if (bytes.byteLength <= MAX_GITIGNORE_BYTES_WEB) {
            addGitIgnoreRulesWeb(matcher, gi.baseRel, decUtf8(bytes).replace(/^\uFEFF/, ''));
          }
        } catch {
          // skip unreadable .gitignore cleanly
        }
      }
      if (matcher.scopes.size === 0) return;
      for (const [rel, item] of Array.from(sideMap.entries())) {
        if (isPathIgnoredByGitIgnoreWeb(matcher, rel, item.isDir)) {
          sideMap.delete(rel);
        }
      }
    };
    await Promise.all([filterMapWithGitIgnore(lm), filterMapWithGitIgnore(rm)]);
  }

  const pairedItems: FilteredItem[] = [];

  // Phase 1: Explicit user "Align With..." manual alignments (highest priority)
  for (const pair of opts.manualAlignments ?? []) {
    if (!pair || !pair.leftRel || !pair.rightRel) continue;
    const lk = cleanRelKey(pair.leftRel, normalizeUnicode);
    const rk = cleanRelKey(pair.rightRel, normalizeUnicode);
    const lItem = lm.get(lk);
    const rItem = rm.get(rk);
    if (!lItem || !rItem) continue;
    const isDir = Boolean(lItem.isDir || rItem.isDir);
    if (ignoreFolderStructure && isDir) continue;
    lm.delete(lk);
    rm.delete(rk);
    const parts = lk.split('/');
    pairedItems.push({
      rel: ignoreFolderStructure ? parts[parts.length - 1] : lk,
      name: parts[parts.length - 1],
      parentRel: ignoreFolderStructure ? '' : parts.slice(0, -1).join('/'),
      depth: ignoreFolderStructure ? 0 : parts.length - 1,
      isDir,
      l: lItem,
      r: rItem,
      alignedRightRelPath: rItem.relPath,
      manuallyAligned: true,
    });
  }

  if (ignoreFolderStructure) {
    // Phase 2A: Flattened basename alignment with duplicate-name disambiguation (B2)
    const leftGroups = new Map<string, Array<{ key: string; item: WebFsItem }>>();
    const rightGroups = new Map<string, Array<{ key: string; item: WebFsItem }>>();

    for (const [k, item] of lm.entries()) {
      if (item.isDir || !passesFilters(k, false)) continue;
      const base = k.includes('/') ? k.slice(k.lastIndexOf('/') + 1) : k;
      const arr = leftGroups.get(base);
      if (arr) arr.push({ key: k, item });
      else leftGroups.set(base, [{ key: k, item }]);
    }
    for (const [k, item] of rm.entries()) {
      if (item.isDir || !passesFilters(k, false)) continue;
      const base = k.includes('/') ? k.slice(k.lastIndexOf('/') + 1) : k;
      const arr = rightGroups.get(base);
      if (arr) arr.push({ key: k, item });
      else rightGroups.set(base, [{ key: k, item }]);
    }

    // Apply alignment overrides across basenames for left groups without direct right match
    if (enabledOverrides.length > 0) {
      for (const [lBase, lArr] of Array.from(leftGroups.entries())) {
        if (rightGroups.has(lBase)) continue;
        for (const rule of enabledOverrides) {
          const rewritten = applyAlignmentOverrideRule(lBase, rule, normalizeUnicode);
          if (rewritten && rightGroups.has(rewritten)) {
            const rArr = rightGroups.get(rewritten)!;
            const pairCnt = Math.min(lArr.length, rArr.length);
            for (let idx = 0; idx < pairCnt; idx++) {
              const li = lArr[idx];
              const ri = rArr[idx];
              pairedItems.push({
                rel: li.key,
                name: lBase,
                parentRel: '',
                depth: 0,
                isDir: false,
                l: li.item,
                r: ri.item,
                alignedRightRelPath: ri.item.relPath,
              });
            }
            lArr.splice(0, pairCnt);
            rArr.splice(0, pairCnt);
            if (lArr.length === 0) leftGroups.delete(lBase);
            if (rArr.length === 0) rightGroups.delete(rewritten);
            break;
          }
        }
      }
    }

    const allBases = Array.from(new Set([...leftGroups.keys(), ...rightGroups.keys()])).sort();
    const parentOf = (rel: string) => (rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '');

    for (const base of allBases) {
      const lArr = (leftGroups.get(base) ?? []).sort((a, b) => a.key.localeCompare(b.key));
      const rArr = (rightGroups.get(base) ?? []).sort((a, b) => a.key.localeCompare(b.key));
      const isDupGroup = lArr.length > 1 || rArr.length > 1;
      const dupTag = isDupGroup ? base : null;

      if (!isDupGroup) {
        const li = lArr[0];
        const ri = rArr[0];
        pairedItems.push({
          rel: li ? li.key : ri.key,
          name: base,
          parentRel: '',
          depth: 0,
          isDir: false,
          l: li?.item,
          r: ri?.item,
          alignedRightRelPath: li && ri && li.item.relPath !== ri.item.relPath ? ri.item.relPath : null,
          duplicateNameGroup: null,
        });
      } else {
        const rUsed = new Uint8Array(rArr.length);
        const lUnmatched: Array<{ key: string; item: WebFsItem }> = [];
        // Prefer matching identical parent directory first inside duplicate basename group
        for (const li of lArr) {
          const lp = parentOf(li.key);
          const matchIdx = rArr.findIndex((ri, idx) => !rUsed[idx] && parentOf(ri.key) === lp);
          if (matchIdx >= 0) {
            rUsed[matchIdx] = 1;
            const ri = rArr[matchIdx];
            pairedItems.push({
              rel: li.key,
              name: `${base} [${lp || '.'}]`,
              parentRel: '',
              depth: 0,
              isDir: false,
              l: li.item,
              r: ri.item,
              alignedRightRelPath: li.item.relPath !== ri.item.relPath ? ri.item.relPath : null,
              duplicateNameGroup: dupTag,
            });
          } else {
            lUnmatched.push(li);
          }
        }
        const rRem = rArr.filter((_, idx) => !rUsed[idx]);
        const pairCount = Math.min(lUnmatched.length, rRem.length);
        for (let idx = 0; idx < pairCount; idx++) {
          const li = lUnmatched[idx];
          const ri = rRem[idx];
          const lp = parentOf(li.key);
          pairedItems.push({
            rel: li.key,
            name: `${base} [${lp || '.'}]`,
            parentRel: '',
            depth: 0,
            isDir: false,
            l: li.item,
            r: ri.item,
            alignedRightRelPath: ri.item.relPath,
            duplicateNameGroup: dupTag,
          });
        }
        for (let idx = pairCount; idx < lUnmatched.length; idx++) {
          const li = lUnmatched[idx];
          const lp = parentOf(li.key);
          pairedItems.push({
            rel: li.key,
            name: `${base} [${lp || '.'}]`,
            parentRel: '',
            depth: 0,
            isDir: false,
            l: li.item,
            duplicateNameGroup: dupTag,
          });
        }
        for (let idx = pairCount; idx < rRem.length; idx++) {
          const ri = rRem[idx];
          const rp = parentOf(ri.key);
          pairedItems.push({
            rel: ri.key,
            name: `${base} [${rp || '.'}]`,
            parentRel: '',
            depth: 0,
            isDir: false,
            r: ri.item,
            duplicateNameGroup: dupTag,
          });
        }
      }
    }
  } else {
    // Phase 2B: Hierarchical path alignment (NFC normalized + Alignment Overrides)
    const exactBoth: string[] = [];
    for (const k of lm.keys()) {
      if (rm.has(k)) exactBoth.push(k);
    }
    for (const k of exactBoth) {
      const l = lm.get(k)!;
      const r = rm.get(k)!;
      lm.delete(k);
      rm.delete(k);
      const isDir = Boolean(l.isDir || r.isDir);
      if (!passesFilters(k, isDir)) continue;
      const parts = k.split('/');
      pairedItems.push({
        rel: k,
        name: parts[parts.length - 1],
        parentRel: parts.slice(0, -1).join('/'),
        depth: parts.length - 1,
        isDir,
        l,
        r,
        alignedRightRelPath: l.relPath !== r.relPath ? r.relPath : null,
      });
    }

    if (enabledOverrides.length > 0) {
      for (const [lk, l] of Array.from(lm.entries())) {
        if (!passesFilters(lk, l.isDir)) continue;
        for (const rule of enabledOverrides) {
          const targetKey = applyAlignmentOverrideRule(lk, rule, normalizeUnicode);
          if (!targetKey || !rm.has(targetKey)) continue;
          const r = rm.get(targetKey)!;
          if (Boolean(l.isDir) !== Boolean(r.isDir)) continue;
          lm.delete(lk);
          rm.delete(targetKey);
          const parts = lk.split('/');
          pairedItems.push({
            rel: lk,
            name: parts[parts.length - 1],
            parentRel: parts.slice(0, -1).join('/'),
            depth: parts.length - 1,
            isDir: Boolean(l.isDir),
            l,
            r,
            alignedRightRelPath: r.relPath,
          });
          break;
        }
      }
    }

    for (const [lk, l] of lm.entries()) {
      if (!passesFilters(lk, l.isDir)) continue;
      const parts = lk.split('/');
      pairedItems.push({
        rel: lk,
        name: parts[parts.length - 1],
        parentRel: parts.slice(0, -1).join('/'),
        depth: parts.length - 1,
        isDir: Boolean(l.isDir),
        l,
      });
    }
    for (const [rk, r] of rm.entries()) {
      if (!passesFilters(rk, r.isDir)) continue;
      const parts = rk.split('/');
      pairedItems.push({
        rel: rk,
        name: parts[parts.length - 1],
        parentRel: parts.slice(0, -1).join('/'),
        depth: parts.length - 1,
        isDir: Boolean(r.isDir),
        r,
      });
    }
  }

  pairedItems.sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : a.name.localeCompare(b.name)));

  // Phase 3: Optional Content Keyword Filter (B3 — bounded <= 4 MiB, skips binary)
  const incKwRaw = (opts.contentIncludeKeyword ?? '').trim();
  const excKwRaw = (opts.contentExcludeKeyword ?? '').trim();
  const hasContentFilter = incKwRaw.length > 0 || excKwRaw.length > 0;
  let filtered: FilteredItem[] = pairedItems;

  if (hasContentFilter) {
    const kwCaseSensitive = Boolean(opts.contentKeywordCaseSensitive);
    const incNeedle = kwCaseSensitive ? incKwRaw : incKwRaw.toLowerCase();
    const excNeedle = kwCaseSensitive ? excKwRaw : excKwRaw.toLowerCase();
    const readTextForKeyword = async (side?: WebFsItem): Promise<string | null> => {
      if (!side || side.isDir || side.isSnapshotEntry || side.size > MAX_CONTENT_KEYWORD_BYTES) {
        return null;
      }
      try {
        const bytes = await readFolderEntryBytesWeb(side.fullPath);
        if (bytes.byteLength > MAX_CONTENT_KEYWORD_BYTES || isProbablyBinary(bytes)) return null;
        const txt = decodeTextWithEncoding(bytes).text;
        return kwCaseSensitive ? txt : txt.toLowerCase();
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        return null;
      }
    };

    const keepFlags = new Uint8Array(pairedItems.length);
    let kwCursor = 0;
    const kwWorkers = Math.min(6, Math.max(1, pairedItems.length));
    await Promise.all(
      Array.from({ length: kwWorkers }, async () => {
        while (true) {
          if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();
          const idx = kwCursor++;
          if (idx >= pairedItems.length) break;
          const item = pairedItems[idx];
          if (item.isDir) {
            keepFlags[idx] = 1;
            continue;
          }
          const [lt, rt] = await Promise.all([
            readTextForKeyword(item.l),
            readTextForKeyword(item.r),
          ]);
          let keep = true;
          if (incNeedle) {
            const matchedL = lt !== null && lt.includes(incNeedle);
            const matchedR = rt !== null && rt.includes(incNeedle);
            if (!matchedL && !matchedR) keep = false;
          }
          if (keep && excNeedle) {
            const hitL = lt !== null && lt.includes(excNeedle);
            const hitR = rt !== null && rt.includes(excNeedle);
            if (hitL || hitR) keep = false;
          }
          keepFlags[idx] = keep ? 1 : 0;
        }
      }),
    );
    filtered = pairedItems.filter((_, idx) => keepFlags[idx] === 1);
  }

  const asyncCandidates: FilteredItem[] = [];
  for (const item of filtered) {
    const { l, r, isDir } = item;
    if (l && r && !isDir) {
      const forceDocText =
        archiveCompareMode === 'documentText' &&
        Boolean(documentKindFromPath(l.fullPath) && documentKindFromPath(r.fullPath));
      if (forceDocText) {
        asyncCandidates.push(item);
      } else if (opts.criteria === 'timestampSize') {
        item.sameContent =
          l.size === r.size && effectiveTimestampDiffMsWeb(l.modifiedMs, r.modifiedMs, opts) === 0;
      } else if (opts.criteria === 'crc32' && l.crc32 != null && r.crc32 != null) {
        item.sameContent = l.size === r.size && l.crc32 === r.crc32;
      } else if (l.sha256 && r.sha256) {
        item.sameContent = l.size === r.size && l.sha256 === r.sha256;
      } else if (opts.criteria !== 'rulesBased' && l.size !== r.size) {
        // Fast-path size pruning: differing byte sizes cannot have identical binary/hash content
        item.sameContent = false;
      } else if (l.size === 0 && r.size === 0) {
        item.sameContent = true;
      } else if (l.isSnapshotEntry && r.isSnapshotEntry) {
        // Both are snapshots without hashes: compare size + timestamp tolerance
        item.sameContent =
          l.size === r.size && effectiveTimestampDiffMsWeb(l.modifiedMs, r.modifiedMs, opts) === 0;
      } else {
        asyncCandidates.push(item);
      }
    }
  }

  // Bounded worker pool with progress & cancellation support.
  // Archives: 2 workers; otherwise 6. Bytes-in-flight capped at ~64 MB to limit memory pressure.
  if (asyncCandidates.length > 0) {
    const total = asyncCandidates.length;
    let cursor = 0;
    let completed = 0;
    let lastEmit = 0;
    const archiveMode =
      isFolderVirtualSourceWeb(leftRoot) ||
      isFolderVirtualSourceWeb(rightRoot) ||
      asyncCandidates.some((c) => Boolean(c.l?.isArchiveEntry || c.r?.isArchiveEntry || c.l?.fullPath.includes('!/') || c.r?.fullPath.includes('!/')));
    const workerCount = Math.min(archiveMode ? 2 : 6, total);
    const MAX_INFLIGHT_BYTES = 64 * 1024 * 1024;
    let inflightBytes = 0;
    let waiters: Array<() => void> = [];
    const acquire = async (cost: number) => {
      while (inflightBytes > 0 && inflightBytes + cost > MAX_INFLIGHT_BYTES) {
        await new Promise<void>((resolve) => waiters.push(resolve));
        if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();
      }
      inflightBytes += cost;
    };
    const release = (cost: number) => {
      inflightBytes -= cost;
      const wake = waiters;
      waiters = [];
      for (const w of wake) w();
    };

    const compareOne = async (item: FilteredItem, l: WebFsItem, r: WebFsItem): Promise<void> => {
      // Snapshot entry vs live/archive file: compare via recorded SHA-256 / CRC32 / metadata
      if (l.isSnapshotEntry || r.isSnapshotEntry) {
        const snapSide = l.isSnapshotEntry ? l : r;
        const liveSide = l.isSnapshotEntry ? r : l;
        if (snapSide.sha256) {
          let liveHash: string;
          if (liveSide.fullPath.includes('!/')) {
            const bytes = await readFolderEntryBytesWeb(liveSide.fullPath);
            liveHash = await sha256BytesWeb(bytes);
          } else {
            liveHash = await hashFileStreamingWeb(liveSide.fullPath, liveSide.size, signal);
          }
          item.sameContent = snapSide.sha256 === liveHash;
          return;
        }
        if (snapSide.crc32 != null) {
          const liveCrc =
            liveSide.crc32 != null
              ? liveSide.crc32
              : computeCrc32Web(await readFolderEntryBytesWeb(liveSide.fullPath));
          item.sameContent = snapSide.crc32 === liveCrc;
          return;
        }
        item.sameContent =
          l.size === r.size && effectiveTimestampDiffMsWeb(l.modifiedMs, r.modifiedMs, opts) === 0;
        return;
      }

      const big = Math.max(l.size, r.size) > LARGE_FILE_THRESHOLD_BYTES;
      const sliceable = canSliceReadWeb(l.fullPath) && canSliceReadWeb(r.fullPath);
      const bothDocs = Boolean(
        documentKindFromPath(l.fullPath) && documentKindFromPath(r.fullPath),
      );
      const allowDocExtract =
        archiveCompareMode === 'documentText' ||
        (archiveCompareMode === 'expand' && opts.criteria === 'rulesBased');
      if ((opts.criteria === 'rulesBased' || (archiveCompareMode === 'documentText' && bothDocs)) && !big) {
        const [bl, br] = await Promise.all([
          readFolderEntryBytesWeb(l.fullPath),
          readFolderEntryBytesWeb(r.fullPath),
        ]);
        let bytesSame = bl.length === br.length;
        for (let i = 0; bytesSame && i < bl.length; i++) {
          if (bl[i] !== br[i]) bytesSame = false;
        }
        if (bytesSame) {
          item.sameContent = true;
          return;
        }
        const rulesOpts: TextDiffOptions = { ...opts.textRules, computeInline: false };
        if (bothDocs && allowDocExtract) {
          try {
            const [el, er] = await Promise.all([
              extractDocumentFromBytes(l.fullPath, bl),
              extractDocumentFromBytes(r.fullPath, br),
            ]);
            if (el && er) {
              const diff = diffTextsWeb(el.text, er.text, rulesOpts);
              const hunks = diff.stats.totalHunks;
              if (hunks === 0) {
                item.sameContent = true;
                item.detail = trWeb('文档正文按规则一致', 'Document body matches by rules');
              } else {
                item.sameContent = false;
                item.detail = trWeb(`${hunks} 处文档正文差异`, `${hunks} document body diff(s)`);
              }
              return;
            }
          } catch {
            // Fall back to binary comparison when extraction fails (e.g. encrypted/scanned PDF or .doc)
          }
          item.sameContent = false;
          item.detail = trWeb('二进制内容不同', 'Binary content differs');
          return;
        }
        if (archiveCompareMode === 'binary' && (bothDocs || isFolderVirtualSourceWeb(l.fullPath))) {
          item.sameContent = false;
          item.detail = trWeb('二进制内容不同', 'Binary content differs');
          return;
        }
        if (isProbablyBinary(bl) || isProbablyBinary(br)) {
          item.sameContent = false;
          item.detail = trWeb('二进制内容不同', 'Binary content differs');
          return;
        }
        const tl = decodeTextWithEncoding(bl).text;
        const tr = decodeTextWithEncoding(br).text;
        const diff = diffTextsWeb(tl, tr, rulesOpts);
        const hunks = diff.stats.totalHunks;
        if (hunks === 0) {
          item.sameContent = true;
          item.detail = trWeb('按规则一致', 'Matches by rules');
        } else {
          item.sameContent = false;
          item.detail = trWeb(`${hunks} 处文本差异`, `${hunks} text diff(s)`);
        }
        return;
      }
      // binary / sha256 / crc32 (without index CRC) / huge rules-based files: byte equality
      if (big && sliceable) {
        item.sameContent = await compareFilesChunkedWeb(l.fullPath, r.fullPath, signal);
        return;
      }
      try {
        const [bl, br] = await Promise.all([
          readFolderEntryBytesWeb(l.fullPath),
          readFolderEntryBytesWeb(r.fullPath),
        ]);
        let same = bl.length === br.length;
        for (let i = 0; same && i < bl.length; i++) {
          if (bl[i] !== br[i]) same = false;
        }
        item.sameContent = same;
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        if (!sliceable) throw err;
        item.sameContent = await compareFilesChunkedWeb(l.fullPath, r.fullPath, signal);
      }
    };

    const runWorker = async () => {
      while (true) {
        if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();
        const idx = cursor++;
        if (idx >= total) break;
        const item = asyncCandidates[idx];
        const l = item.l!;
        const r = item.r!;
        const big = Math.max(l.size, r.size) > LARGE_FILE_THRESHOLD_BYTES;
        const sliceable = canSliceReadWeb(l.fullPath) && canSliceReadWeb(r.fullPath);
        const cost = big && sliceable ? SLICE_CHUNK_BYTES * 2 : Math.max(1, l.size + r.size);
        await acquire(cost);
        try {
          await compareOne(item, l, r);
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
          item.sameContent = false;
          item.unreadable = true;
        } finally {
          release(cost);
        }
        completed++;
        const now = performance.now();
        if (hooks?.onProgress && (completed === total || now - lastEmit >= 48)) {
          lastEmit = now;
          hooks.onProgress(completed, total, item.rel);
        }
      }
    };

    await Promise.all(Array.from({ length: workerCount }, () => runWorker()));
    if (signal.aborted || harmonyIsScanCancelled()) throw createAbortError();
  }

  let entries: FolderEntryNodeWeb[] = [];
  for (const item of filtered) {
    const { rel, name, parentRel, depth, isDir, l, r } = item;
    let status: FolderDiffStatus = 'same';
    let detail: string | null = null;
    let contentDiff = false;
    if (l && r) {
      if (!isDir) {
        const sameContent = Boolean(item.sameContent);
        const tsDiffMs = effectiveTimestampDiffMsWeb(l.modifiedMs, r.modifiedMs, opts);
        if (item.unreadable) {
          status = 'diff';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
          contentDiff = false;
        } else if (sameContent) {
          status = 'same';
          detail = item.detail ?? null;
        } else if (tsDiffMs > 0) {
          status = 'leftNewer';
          detail =
            item.detail ??
            (opts.criteria === 'timestampSize'
              ? l.size !== r.size
                ? trWeb('大小不同 · 左侧较新', 'Size differs · left newer')
                : trWeb('左侧较新', 'Left newer')
              : trWeb('二进制内容不同', 'Binary content differs'));
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else if (tsDiffMs < 0) {
          status = 'rightNewer';
          detail =
            item.detail ??
            (opts.criteria === 'timestampSize'
              ? l.size !== r.size
                ? trWeb('大小不同 · 右侧较新', 'Size differs · right newer')
                : trWeb('右侧较新', 'Right newer')
              : trWeb('二进制内容不同', 'Binary content differs'));
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else {
          status = 'diff';
          detail = item.detail ?? trWeb('内容不同', 'Content differs');
          contentDiff = true;
        }
      }
    } else if (l) {
      status = 'leftOrphan';
    } else {
      status = 'rightOrphan';
    }

    const isManuallyIgnored =
      ignoredRelSet.size > 0 &&
      (ignoredRelSet.has(cleanRelKey(rel, normalizeUnicode)) ||
        (item.l != null && ignoredRelSet.has(cleanRelKey(item.l.relPath, normalizeUnicode))) ||
        (item.r != null && ignoredRelSet.has(cleanRelKey(item.r.relPath, normalizeUnicode))));
    if (isManuallyIgnored && !isDir) {
      status = 'same';
      contentDiff = false;
      detail = trWeb('已手动忽略', 'Manually ignored');
    }

    const fileNameForArchive = l?.relPath ?? r?.relPath ?? name;
    const isArchiveEntryFlag =
      !isDir &&
      archiveCompareMode === 'expand' &&
      isFolderVirtualSourceWeb(fileNameForArchive);

    const node: FolderEntryNodeWeb = {
      relPath: rel,
      name,
      parentRel,
      depth,
      isDir,
      isArchive: isArchiveEntryFlag,
      status,
      left: l
        ? {
            fullPath: l.fullPath,
            size: l.size,
            modifiedMs: l.modifiedMs,
            isDir: l.isDir,
            isArchiveEntry: Boolean(l.isArchiveEntry),
            crc32: l.crc32 ?? null,
          }
        : null,
      right: r
        ? {
            fullPath: r.fullPath,
            size: r.size,
            modifiedMs: r.modifiedMs,
            isDir: r.isDir,
            isArchiveEntry: Boolean(r.isArchiveEntry),
            crc32: r.crc32 ?? null,
          }
        : null,
      detail,
      pairedRelPath: null,
      contentDiff,
      diffChildCount: 0,
      ...(item.alignedRightRelPath ? { alignedRightRelPath: item.alignedRightRelPath } : {}),
      ...(item.manuallyAligned ? { manuallyAligned: true } : {}),
      ...(isManuallyIgnored ? { manuallyIgnored: true } : {}),
      ...(item.duplicateNameGroup ? { duplicateNameGroup: item.duplicateNameGroup } : {}),
    };
    entries.push(node);
  }

  if (opts.ignoreEmptyDirs || includeMasks.length > 0 || hasContentFilter) {
    const nonEmptyDirs = new Set<string>();
    for (const e of entries) {
      if (e.isDir) continue;
      let p = e.parentRel;
      while (p) {
        nonEmptyDirs.add(p);
        p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
      }
    }
    entries = entries.filter((e) => !e.isDir || nonEmptyDirs.has(e.relPath));
  }

  // Optional renamed/moved file detection before directory status bubbling
  const renamedPairs = opts.detectRenames ? await detectRenamesWeb(entries, signal) : 0;

  // Bubble child status, contentDiff & diffChildCount to parent dirs
  const dirAgg = new Map<string, FolderDiffStatus>();
  const dirContentDiff = new Set<string>();
  const dirDiffCount = new Map<string, number>();
  for (const e of entries) {
    if (e.isDir) continue;
    let p = e.parentRel;
    while (p) {
      const cur = dirAgg.get(p) ?? 'same';
      dirAgg.set(p, cur === 'same' ? e.status : cur === e.status || e.status === 'same' ? cur : 'diff');
      if (e.contentDiff) dirContentDiff.add(p);
      if (e.status !== 'same') dirDiffCount.set(p, (dirDiffCount.get(p) ?? 0) + 1);
      p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
    }
  }
  for (const e of entries) {
    if (e.isDir && e.left && e.right) {
      if (dirAgg.has(e.relPath)) e.status = dirAgg.get(e.relPath)!;
      if (dirContentDiff.has(e.relPath)) e.contentDiff = true;
      if (dirDiffCount.has(e.relPath)) e.diffChildCount = dirDiffCount.get(e.relPath)!;
    }
  }

  const stats = {
    totalItems: 0,
    sameFiles: 0,
    diffFiles: 0,
    contentDiffFiles: 0,
    leftNewerFiles: 0,
    rightNewerFiles: 0,
    leftOrphanFiles: 0,
    rightOrphanFiles: 0,
    renamedFiles: renamedPairs,
    totalLeftBytes: 0,
    totalRightBytes: 0,
    elapsedMs: Math.round(performance.now() - t0),
  };
  for (const e of entries) {
    if (e.isDir) continue;
    stats.totalItems++;
    stats.totalLeftBytes += e.left?.size ?? 0;
    stats.totalRightBytes += e.right?.size ?? 0;
    if (e.contentDiff) stats.contentDiffFiles++;
    if (e.status === 'same') stats.sameFiles++;
    else if (e.status === 'leftNewer') stats.leftNewerFiles++;
    else if (e.status === 'rightNewer') stats.rightNewerFiles++;
    else if (e.status === 'leftOrphan') stats.leftOrphanFiles++;
    else if (e.status === 'rightOrphan') stats.rightOrphanFiles++;
    else if (e.status === 'renamed') {
      // Pair count is tracked in `stats.renamedFiles` (matching Rust core).
    } else stats.diffFiles++;
  }

  return {
    leftRoot,
    rightRoot,
    leftIsArchive: isFolderVirtualSourceWeb(leftRoot),
    rightIsArchive: isFolderVirtualSourceWeb(rightRoot),
    entries,
    stats,
    ...(truncated ? { truncated: true } : {}),
  };
  } finally {
    job.cleanup();
  }
}

export async function planFolderSyncWeb(
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  opts: FolderCompareOptions,
): Promise<SyncPlan> {
  const cmp = await compareFoldersWeb(leftRoot, rightRoot, opts);
  const isTruncated = Boolean(cmp.truncated);
  const items: SyncActionItem[] = [];
  let copyToRightCount = 0;
  let copyToLeftCount = 0;
  let deleteLeftCount = 0;
  let deleteRightCount = 0;
  let conflictCount = 0;
  let totalTransferBytes = 0;

  const truncatedSkipReason = trWeb(
    '目录扫描因条目或深度上限被截断，出于安全已禁用镜像删除',
    'Directory listing was truncated — mirror deletion disabled for safety',
  );

  for (const e of cmp.entries) {
    if (e.isDir || e.status === 'same') continue;
    const ls = e.left?.size ?? 0;
    const rs = e.right?.size ?? 0;
    let action: SyncActionKind | null = null;
    let reason = '';
    let size = 0;

    if (preset === 'updateLeftToRight' && (e.status === 'leftOrphan' || e.status === 'leftNewer' || e.status === 'diff')) {
      action = 'copyLeftToRight'; size = ls; reason = trWeb('更新右侧', 'Update right');
    } else if (preset === 'updateRightToLeft' && (e.status === 'rightOrphan' || e.status === 'rightNewer' || e.status === 'diff')) {
      action = 'copyRightToLeft'; size = rs; reason = trWeb('更新左侧', 'Update left');
    } else if (preset === 'mirrorLeftToRight') {
      if (e.status === 'rightOrphan') {
        if (isTruncated) {
          action = 'skip'; size = rs; reason = truncatedSkipReason;
        } else {
          action = 'deleteRight'; size = rs; reason = trWeb('镜像删除右侧', 'Mirror: delete right');
        }
      } else {
        action = 'copyLeftToRight'; size = ls; reason = trWeb('镜像同步到右侧', 'Mirror to right');
      }
    } else if (preset === 'mirrorRightToLeft') {
      if (e.status === 'leftOrphan') {
        if (isTruncated) {
          action = 'skip'; size = ls; reason = truncatedSkipReason;
        } else {
          action = 'deleteLeft'; size = ls; reason = trWeb('镜像删除左侧', 'Mirror: delete left');
        }
      } else {
        action = 'copyRightToLeft'; size = rs; reason = trWeb('镜像同步到左侧', 'Mirror to left');
      }
    } else if (preset === 'twoWayUpdate') {
      if (e.status === 'leftOrphan' || e.status === 'leftNewer') {
        action = 'copyLeftToRight'; size = ls; reason = trWeb('双向同步 → 右侧', 'Two-way sync → right');
      } else if (e.status === 'rightOrphan' || e.status === 'rightNewer') {
        action = 'copyRightToLeft'; size = rs; reason = trWeb('双向同步 → 左侧', 'Two-way sync → left');
      } else {
        action = 'conflict'; size = Math.max(ls, rs); reason = trWeb('双方同时修改（冲突）', 'Changed on both sides (conflict)');
      }
    }
    if (action) {
      if (action === 'copyLeftToRight') { copyToRightCount++; totalTransferBytes += size; }
      else if (action === 'copyRightToLeft') { copyToLeftCount++; totalTransferBytes += size; }
      else if (action === 'deleteLeft') deleteLeftCount++;
      else if (action === 'deleteRight') deleteRightCount++;
      else if (action === 'conflict') conflictCount++;
      items.push({
        relPath: e.relPath,
        isDir: false,
        action,
        enabled: action !== 'conflict' && action !== 'skip',
        size,
        reason,
      });
    }
  }
  return {
    preset, leftRoot, rightRoot, items,
    copyToRightCount, copyToLeftCount, deleteLeftCount, deleteRightCount, conflictCount, totalTransferBytes,
    ...(isTruncated ? { truncated: true } : {}),
  };
}

/**
 * Deletes a file or directory using HarmonyOS recoverable trash (`moveToTrash`) when `useTrash`
 * is true and the native bridge supports it, otherwise falling back to `deletePathWeb`.
 */
export async function deletePathWithTrashWeb(target: string, useTrash = true): Promise<void> {
  const harmony = getHarmonyBridge();
  if (harmony && isNativeFsPath(target)) {
    if (useTrash && typeof harmony.moveToTrash === 'function') {
      const moved = await harmonyMoveToTrash(target);
      if (!moved) {
        throw new Error(`移入回收站失败 / Failed to move to Trash: ${target}`);
      }
      return;
    }
    const ok = await harmony.deletePath(target);
    if (!ok) {
      throw new Error(`删除失败 / Delete failed: ${target}`);
    }
    return;
  }
  await deletePathWeb(target);
}

export async function executeFolderSyncWeb(
  leftRoot: string,
  rightRoot: string,
  items: SyncActionItem[],
  optionsOrPermanent?:
    | boolean
    | {
        useTrash?: boolean;
        permanentDelete?: boolean;
        conflictPolicy?: SyncConflictPolicyWeb;
      },
): Promise<SyncExecutionReportExtendedWeb> {
  const report: SyncExecutionReportExtendedWeb = {
    copiedFiles: 0,
    deletedItems: 0,
    skippedItems: 0,
    bytesTransferred: 0,
    errors: [],
    conflictCopiesCreated: 0,
  };
  const sepL = leftRoot.endsWith('/') ? '' : '/';
  const sepR = rightRoot.endsWith('/') ? '' : '/';
  const harmony = getHarmonyBridge();
  const useTrash =
    typeof optionsOrPermanent === 'boolean'
      ? !optionsOrPermanent
      : optionsOrPermanent?.useTrash !== undefined
        ? Boolean(optionsOrPermanent.useTrash)
        : optionsOrPermanent?.permanentDelete !== undefined
          ? !optionsOrPermanent.permanentDelete
          : true;
  const conflictPolicy: SyncConflictPolicyWeb =
    typeof optionsOrPermanent === 'object' && optionsOrPermanent?.conflictPolicy
      ? optionsOrPermanent.conflictPolicy
      : 'skip';
  const reservedConflictPaths = new Set<string>();

  const copySingleFile = async (src: string, dst: string, fallbackSize: number): Promise<void> => {
    if (harmony && isNativeFsPath(src) && isNativeFsPath(dst)) {
      const ok = await harmony.copyFile(src, dst);
      if (!ok) throw new Error('复制失败 / Copy failed');
      report.copiedFiles++;
      report.bytesTransferred += fallbackSize;
    } else {
      const b = await readFolderEntryBytesWeb(src);
      await writeRawBytesWeb(dst, b, false);
      report.copiedFiles++;
      report.bytesTransferred += b.byteLength;
    }
  };

  const allocateUniqueConflictTarget = async (
    targetRoot: string,
    sep: string,
    rel: string,
    side: 'left' | 'right',
  ): Promise<string> => {
    for (let attempt = 1; attempt <= 9999; attempt++) {
      const candRel = buildConflictCopyNameWeb(rel, side, attempt);
      const candFull = `${targetRoot}${sep}${candRel}`;
      if (reservedConflictPaths.has(candFull)) continue;
      const existing = await statFileWeb(candFull).catch(() => null);
      if (!existing) {
        reservedConflictPaths.add(candFull);
        return candFull;
      }
    }
    throw new Error(`无法为冲突副本分配唯一文件名 / Exhausted unique conflict copy names for: ${rel}`);
  };

  for (const item of items) {
    if (item.action === 'skip') {
      report.skippedItems++;
      continue;
    }
    if (item.action === 'conflict') {
      if (conflictPolicy === 'skip') {
        report.skippedItems++;
        continue;
      }
    } else if (!item.enabled) {
      report.skippedItems++;
      continue;
    }

    const rel = String(item.relPath ?? '');
    if (
      !rel ||
      rel.includes('\0') ||
      rel.includes('\\') ||
      rel.startsWith('/') ||
      rel.split('/').some((seg) => seg === '..' || seg === '.')
    ) {
      report.errors.push(`非法相对路径 / Unsafe relative path: ${rel}`);
      continue;
    }
    const lp = `${leftRoot}${sepL}${rel}`;
    const rp = `${rightRoot}${sepR}${rel}`;
    try {
      if (item.action === 'copyLeftToRight') {
        await copySingleFile(lp, rp, item.size);
      } else if (item.action === 'copyRightToLeft') {
        await copySingleFile(rp, lp, item.size);
      } else if (item.action === 'deleteLeft') {
        await deletePathWithTrashWeb(lp, useTrash);
        report.deletedItems++;
      } else if (item.action === 'deleteRight') {
        await deletePathWithTrashWeb(rp, useTrash);
        report.deletedItems++;
      } else if (item.action === 'conflict') {
        const [lStat, rStat] = await Promise.all([
          statFileWeb(lp).catch(() => null),
          statFileWeb(rp).catch(() => null),
        ]);
        if (!lStat || !rStat || lStat.isDir || rStat.isDir) {
          report.skippedItems++;
          continue;
        }
        if (conflictPolicy === 'keepNewer') {
          if (lStat.modifiedMs > rStat.modifiedMs) {
            await copySingleFile(lp, rp, lStat.size);
          } else if (rStat.modifiedMs > lStat.modifiedMs) {
            await copySingleFile(rp, lp, rStat.size);
          } else {
            report.skippedItems++;
          }
        } else if (conflictPolicy === 'keepLarger') {
          if (lStat.size > rStat.size) {
            await copySingleFile(lp, rp, lStat.size);
          } else if (rStat.size > lStat.size) {
            await copySingleFile(rp, lp, rStat.size);
          } else {
            report.skippedItems++;
          }
        } else if (conflictPolicy === 'renameBoth') {
          const rightTarget = await allocateUniqueConflictTarget(rightRoot, sepR, rel, 'left');
          await copySingleFile(lp, rightTarget, lStat.size);
          report.conflictCopiesCreated = (report.conflictCopiesCreated ?? 0) + 1;

          const leftTarget = await allocateUniqueConflictTarget(leftRoot, sepL, rel, 'right');
          await copySingleFile(rp, leftTarget, rStat.size);
          report.conflictCopiesCreated = (report.conflictCopiesCreated ?? 0) + 1;
        } else {
          report.skippedItems++;
        }
      }
    } catch (err) {
      report.errors.push(`${item.relPath}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  return report;
}

// ---------- 3-Way Folder Merge Engine (Demo + HarmonyOS FS) ----------

function isLikelyTextBytes(bytes: Uint8Array): boolean {
  return !isProbablyBinary(bytes);
}

function isSafeRelPath(rel: string): boolean {
  return (
    Boolean(rel) &&
    !rel.includes('\0') &&
    !rel.includes('\\') &&
    !rel.startsWith('/') &&
    !rel.split('/').some((seg) => seg === '..' || seg === '.' || seg === '')
  );
}

export async function compareFoldersThreeWayWeb(
  leftRoot: string,
  baseRoot: string,
  rightRoot: string,
  opts: FolderCompareOptions,
  signal?: AbortSignal,
): Promise<FolderMergePlan> {
  const t0 = performance.now();
  if (signal?.aborted) throw createAbortError();
  const [lScan, bScan, rScan] = await Promise.all([
    scanFolderWeb(leftRoot, signal),
    scanFolderWeb(baseRoot, signal),
    scanFolderWeb(rightRoot, signal),
  ]);
  const lm = lScan.entries;
  const bm = bScan.entries;
  const rm = rScan.entries;
  const truncated = Boolean(lScan.truncated || bScan.truncated || rScan.truncated);
  const keys = Array.from(new Set([...lm.keys(), ...bm.keys(), ...rm.keys()])).sort();
  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);

  const filteredKeys: Array<{
    rel: string;
    name: string;
    parentRel: string;
    depth: number;
    l?: WebFsItem;
    b?: WebFsItem;
    r?: WebFsItem;
    isDir: boolean;
  }> = [];
  for (const rel of keys) {
    const l = lm.get(rel);
    const b = bm.get(rel);
    const r = rm.get(rel);
    const isDir = Boolean(l?.isDir || b?.isDir || r?.isDir);
    const parts = rel.split('/');
    const depth = parts.length - 1;
    if (opts.maxDepth != null && depth >= opts.maxDepth) continue;
    const name = parts[parts.length - 1];
    if (excludeMasks.length > 0 && matchesCompiledMasks(rel, name, excludeMasks)) continue;
    if (!isDir && includeMasks.length > 0 && !matchesCompiledMasks(rel, name, includeMasks)) continue;
    filteredKeys.push({
      rel,
      name,
      parentRel: parts.slice(0, -1).join('/'),
      depth,
      l,
      b,
      r,
      isDir,
    });
  }

  const MAX_TEXT_MERGE_BYTES = 4 * 1024 * 1024;
  const checkTwoFilesEqual = async (
    a: WebFsItem,
    b: WebFsItem,
  ): Promise<boolean | null> => {
    if (a.size !== b.size) return false;
    try {
      return await compareFilesChunkedWeb(a.fullPath, b.fullPath, signal);
    } catch (err) {
      if ((err as { name?: string })?.name === 'AbortError') throw err;
      return null;
    }
  };

  const probeIsText = async (entry: WebFsItem, isDocContainer: boolean): Promise<boolean> => {
    if (isDocContainer || entry.size > MAX_TEXT_MERGE_BYTES) return false;
    try {
      const src = await openByteSourceWeb(entry.fullPath, true);
      const head = await src.read(0, Math.min(8192, src.size));
      return isLikelyTextBytes(head);
    } catch {
      return false;
    }
  };

  const results: Array<FolderMergeEntry | undefined> = new Array(filteredKeys.length);
  const CONCURRENCY = 4;
  let nextIdx = 0;

  const evaluateItem = async (item: (typeof filteredKeys)[number]): Promise<FolderMergeEntry> => {
    if (signal?.aborted) throw createAbortError();
    const { rel, name, parentRel, depth, l, b, r, isDir } = item;
    let status: FolderMergeStatus = 'unchanged';
    let action: FolderMergeAction = 'skip';
    let isText = false;
    let autoMergeable: boolean | null = null;
    let detail: string | null = null;

    if (isDir) {
      if (l && b && r) {
        status = 'unchanged';
        action = 'skip';
      } else if (!b && l && r) {
        status = 'addedBothSame';
        action = 'takeLeft';
      } else if (!b && l) {
        status = 'addedLeft';
        action = 'takeLeft';
      } else if (!b && r) {
        status = 'addedRight';
        action = 'takeRight';
      } else if (b && !l && !r) {
        status = 'deletedBoth';
        action = 'delete';
      } else if (b && !l && r) {
        status = 'deletedLeft';
        action = 'delete';
      } else if (b && l && !r) {
        status = 'deletedRight';
        action = 'delete';
      }
    } else {
      const isDocContainer = documentKindFromPath(rel) !== null;
      const presentCount = (l ? 1 : 0) + (b ? 1 : 0) + (r ? 1 : 0);
      if (presentCount === 1 || (!l && !r && b)) {
        const lone = l ?? r ?? b;
        if (lone) {
          isText = await probeIsText(lone, isDocContainer);
        }
        if (!b && l) {
          status = 'addedLeft';
          action = 'takeLeft';
        } else if (!b && r) {
          status = 'addedRight';
          action = 'takeRight';
        } else if (b && !l && !r) {
          status = 'deletedBoth';
          action = 'delete';
        }
      } else if (b && l && r) {
        // Streaming size-pruned equality checks work on files >64 MB without loading full buffers into RAM.
        const [lEqB, rEqB] = await Promise.all([
          checkTwoFilesEqual(l, b),
          checkTwoFilesEqual(r, b),
        ]);
        if (lEqB === null || rEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqB && rEqB) {
          status = 'unchanged';
          action = 'takeBase';
          isText = await probeIsText(l, isDocContainer);
        } else if (!lEqB && rEqB) {
          status = 'changedLeft';
          action = 'takeLeft';
          isText = await probeIsText(l, isDocContainer);
        } else if (lEqB && !rEqB) {
          status = 'changedRight';
          action = 'takeRight';
          isText = await probeIsText(r, isDocContainer);
        } else {
          const lEqR = await checkTwoFilesEqual(l, r);
          if (lEqR === null) {
            status = 'conflict';
            autoMergeable = false;
            action = 'unresolved';
            detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
          } else if (lEqR) {
            status = 'changedBothSame';
            action = 'takeLeft';
            isText = await probeIsText(l, isDocContainer);
          } else {
            status = 'conflict';
            const canTextMerge =
              !isDocContainer &&
              l.size <= MAX_TEXT_MERGE_BYTES &&
              b.size <= MAX_TEXT_MERGE_BYTES &&
              r.size <= MAX_TEXT_MERGE_BYTES;
            if (canTextMerge) {
              const [lb, bb, rb] = await Promise.all([
                readRawBytesWeb(l.fullPath).catch(() => null),
                readRawBytesWeb(b.fullPath).catch(() => null),
                readRawBytesWeb(r.fullPath).catch(() => null),
              ]);
              if (lb && bb && rb && isLikelyTextBytes(lb) && isLikelyTextBytes(bb) && isLikelyTextBytes(rb)) {
                isText = true;
                const mergeRes = mergeThreeWayWeb(decUtf8(lb), decUtf8(bb), decUtf8(rb));
                autoMergeable = mergeRes.conflictCount === 0;
                action = autoMergeable ? 'mergeText' : 'unresolved';
                detail = autoMergeable
                  ? trWeb(
                      `可自动三路文本合并（${mergeRes.autoMergedCount} 处非重叠改动）`,
                      `Auto-mergeable (${mergeRes.autoMergedCount} non-overlapping changes)`,
                    )
                  : trWeb(
                      `存在 ${mergeRes.conflictCount} 处文本冲突`,
                      `${mergeRes.conflictCount} text conflict(s)`,
                    );
              } else {
                autoMergeable = false;
                action = 'unresolved';
                detail = trWeb('两侧二进制文件同时改动', 'Binary file changed on both sides');
              }
            } else {
              autoMergeable = false;
              action = 'unresolved';
              detail = isDocContainer
                ? trWeb(
                    '两侧文档文件同时改动，请手动选择保留版本',
                    'Document file changed on both sides; choose a version to keep',
                  )
                : trWeb('两侧文件同时改动（大文件或二进制）', 'File changed on both sides (large or binary)');
            }
          }
        }
      } else if (!b && l && r) {
        const lEqR = await checkTwoFilesEqual(l, r);
        isText = await probeIsText(l, isDocContainer);
        if (lEqR === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqR) {
          status = 'addedBothSame';
          action = 'takeLeft';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb(
            '两侧同时新增同名但内容不同的文件',
            'Added on both sides with different content',
          );
        }
      } else if (b && !l && r) {
        const rEqB = await checkTwoFilesEqual(r, b);
        isText = await probeIsText(r, isDocContainer);
        if (rEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (rEqB) {
          status = 'deletedLeft';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('左侧删除但右侧有修改', 'Deleted on left, modified on right');
        }
      } else if (b && l && !r) {
        const lEqB = await checkTwoFilesEqual(l, b);
        isText = await probeIsText(l, isDocContainer);
        if (lEqB === null) {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
        } else if (lEqB) {
          status = 'deletedRight';
          action = 'delete';
        } else {
          status = 'conflict';
          autoMergeable = false;
          action = 'unresolved';
          detail = trWeb('右侧删除但左侧有修改', 'Deleted on right, modified on left');
        }
      }
    }

    return {
      relPath: rel,
      name,
      parentRel,
      depth,
      isDir,
      status,
      action,
      left: l ? { fullPath: l.fullPath, size: l.size, modifiedMs: l.modifiedMs, isDir: l.isDir, isArchiveEntry: false } : null,
      base: b ? { fullPath: b.fullPath, size: b.size, modifiedMs: b.modifiedMs, isDir: b.isDir, isArchiveEntry: false } : null,
      right: r ? { fullPath: r.fullPath, size: r.size, modifiedMs: r.modifiedMs, isDir: r.isDir, isArchiveEntry: false } : null,
      isText,
      autoMergeable,
      detail,
    };
  };

  const workerCount = Math.min(CONCURRENCY, Math.max(1, filteredKeys.length));
  await Promise.all(
    Array.from({ length: workerCount }, async () => {
      while (true) {
        if (signal?.aborted) throw createAbortError();
        const idx = nextIdx++;
        if (idx >= filteredKeys.length) break;
        results[idx] = await evaluateItem(filteredKeys[idx]);
      }
    }),
  );

  const entries: FolderMergeEntry[] = [];
  const stats: FolderMergeStats = {
    totalFiles: 0,
    unchanged: 0,
    changedLeft: 0,
    changedRight: 0,
    changedBothSame: 0,
    conflicts: 0,
    addedLeft: 0,
    addedRight: 0,
    addedBothSame: 0,
    deletedLeft: 0,
    deletedRight: 0,
    deletedBoth: 0,
    autoMergeableConflicts: 0,
    elapsedMs: 0,
  };
  for (const entry of results) {
    if (!entry) continue;
    entries.push(entry);
    if (!entry.isDir) {
      stats.totalFiles++;
      if (entry.status === 'unchanged') stats.unchanged++;
      else if (entry.status === 'changedLeft') stats.changedLeft++;
      else if (entry.status === 'changedRight') stats.changedRight++;
      else if (entry.status === 'changedBothSame') stats.changedBothSame++;
      else if (entry.status === 'conflict') {
        stats.conflicts++;
        if (entry.autoMergeable) stats.autoMergeableConflicts++;
      } else if (entry.status === 'addedLeft') stats.addedLeft++;
      else if (entry.status === 'addedRight') stats.addedRight++;
      else if (entry.status === 'addedBothSame') stats.addedBothSame++;
      else if (entry.status === 'deletedLeft') stats.deletedLeft++;
      else if (entry.status === 'deletedRight') stats.deletedRight++;
      else if (entry.status === 'deletedBoth') stats.deletedBoth++;
    }
  }

  stats.elapsedMs = Math.round(performance.now() - t0);
  return {
    leftRoot,
    baseRoot,
    rightRoot,
    entries,
    stats,
    permanentDelete: false,
    ...(truncated ? { truncated: true } : {}),
  };
}

export async function executeFolderMergeWeb(
  plan: FolderMergePlan,
  outputDir: string,
  options?: { useTrash?: boolean },
): Promise<FolderMergeReport> {
  const cleanOut = outputDir.replace(/\/+$/, '');
  const useTrash = options?.useTrash !== undefined ? Boolean(options.useTrash) : !plan.permanentDelete;
  const report: FolderMergeReport = {
    outputRoot: cleanOut,
    writtenFiles: 0,
    autoMergedFiles: 0,
    deletedItems: 0,
    createdDirs: 0,
    skippedItems: 0,
    bytesWritten: 0,
    conflicts: [],
    errors: [],
  };

  const pendingDeletes: FolderMergeEntry[] = [];
  const retainedDirs = new Set<string>();
  const markRetainedAncestors = (rel: string) => {
    let cur = rel;
    while (cur.includes('/')) {
      cur = cur.slice(0, cur.lastIndexOf('/'));
      retainedDirs.add(cur);
    }
  };

  for (const e of plan.entries) {
    if (!isSafeRelPath(e.relPath)) {
      report.errors.push(`非法相对路径 / Unsafe relative path: ${e.relPath}`);
      continue;
    }
    const targetPath = `${cleanOut}/${e.relPath}`;
    if (e.action === 'skip') {
      report.skippedItems++;
      continue;
    }
    if (e.action === 'delete') {
      pendingDeletes.push(e);
      continue;
    }
    markRetainedAncestors(e.relPath);
    if (e.isDir) retainedDirs.add(e.relPath);

    if (e.action === 'unresolved') {
      report.conflicts.push({
        relPath: e.relPath,
        reason: e.detail || trWeb('未解决的三方合并冲突', 'Unresolved three-way merge conflict'),
        leftPath: e.left?.fullPath ?? null,
        basePath: e.base?.fullPath ?? null,
        rightPath: e.right?.fullPath ?? null,
        outputPath: targetPath,
        isText: e.isText,
      });
      continue;
    }
    if (e.isDir) {
      const parts = e.relPath.split('/').filter(Boolean);
      let curParent = cleanOut;
      for (const part of parts) {
        try {
          await createDirPathWeb(curParent, part);
        } catch {
          // directory may already exist
        }
        curParent = `${curParent}/${part}`;
      }
      report.createdDirs++;
      continue;
    }
    try {
      if (e.action === 'takeLeft' && e.left) {
        const bytes = await readRawBytesWeb(e.left.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'takeRight' && e.right) {
        const bytes = await readRawBytesWeb(e.right.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'takeBase' && e.base) {
        const bytes = await readRawBytesWeb(e.base.fullPath);
        await writeRawBytesWeb(targetPath, bytes, false);
        report.writtenFiles++;
        report.bytesWritten += bytes.length;
      } else if (e.action === 'mergeText' && e.left && e.base && e.right) {
        if (documentKindFromPath(e.relPath)) {
          report.conflicts.push({
            relPath: e.relPath,
            reason: trWeb(
              '文档容器文件不支持自动纯文本合并，请显式选择保留左侧、右侧或基准版本',
              'Document container files cannot be auto-merged as plain text; choose Take Left, Take Right, or Take Base',
            ),
            leftPath: e.left.fullPath,
            basePath: e.base.fullPath,
            rightPath: e.right.fullPath,
            outputPath: targetPath,
            isText: false,
          });
          continue;
        }
        const [ld, bd, rd] = await Promise.all([
          readTextFileWeb(e.left.fullPath),
          readTextFileWeb(e.base.fullPath),
          readTextFileWeb(e.right.fullPath),
        ]);
        const merged = mergeThreeWayWeb(ld.content, bd.content, rd.content);
        if (merged.conflictCount > 0) {
          report.conflicts.push({
            relPath: e.relPath,
            reason: trWeb(
              `自动合并存在 ${merged.conflictCount} 处冲突`,
              `Auto-merge has ${merged.conflictCount} conflict(s)`,
            ),
            leftPath: e.left.fullPath,
            basePath: e.base.fullPath,
            rightPath: e.right.fullPath,
            outputPath: targetPath,
            isText: true,
          });
        } else {
          const bytes = encUtf8(merged.mergedText);
          await writeRawBytesWeb(targetPath, bytes, false);
          report.writtenFiles++;
          report.autoMergedFiles++;
          report.bytesWritten += bytes.length;
        }
      } else {
        report.skippedItems++;
      }
    } catch (err) {
      report.errors.push(`${e.relPath}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  // Execute deletions deepest-first so children are removed before parents and already-deleted subtrees are skipped
  const slashCount = (p: string): number => {
    let n = 0;
    for (let i = 0; i < p.length; i++) if (p[i] === '/') n++;
    return n;
  };
  pendingDeletes.sort(
    (a, b) =>
      slashCount(b.relPath) - slashCount(a.relPath) ||
      Number(a.isDir) - Number(b.isDir) ||
      b.relPath.length - a.relPath.length ||
      b.relPath.localeCompare(a.relPath),
  );
  const deletedDirs = new Set<string>();
  const hasDeletedAncestor = (rel: string): boolean => {
    let cur = rel;
    while (cur.includes('/')) {
      cur = cur.slice(0, cur.lastIndexOf('/'));
      if (deletedDirs.has(cur)) return true;
    }
    return false;
  };
  for (const e of pendingDeletes) {
    if (hasDeletedAncestor(e.relPath)) {
      continue;
    }
    if (e.isDir && retainedDirs.has(e.relPath)) {
      report.skippedItems++;
      continue;
    }
    const targetPath = `${cleanOut}/${e.relPath}`;
    if (e.isDir) {
      try {
        await deletePathWithTrashWeb(targetPath, useTrash);
        deletedDirs.add(e.relPath);
        report.deletedItems++;
      } catch {
        // ignore if absent in outputDir
      }
    } else {
      try {
        await deletePathWithTrashWeb(targetPath, useTrash);
        report.deletedItems++;
      } catch (err) {
        report.errors.push(`${e.relPath}: ${err instanceof Error ? err.message : String(err)}`);
      }
    }
  }

  return report;
}


export function exportFolderDiffCsvWeb(result: FolderCompareResult): string {
  const esc = (raw: string) => {
    const trimmed = raw.trimStart();
    const v = /^[=+\-@\t\r\n]/.test(trimmed) || /^[\t\r\n]/.test(raw) ? `'${raw}` : raw;
    return /[",\r\n]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
  };
  const lines: string[] = [
    'Relative Path,Type,Status,Left Size,Left Modified,Right Size,Right Modified,Detail',
  ];
  for (const e of result.entries) {
    const entryType = e.isDir ? 'dir' : e.isArchive ? 'archive' : 'file';
    lines.push(
      [
        esc(e.relPath),
        entryType,
        e.status,
        e.left && !e.isDir ? String(e.left.size) : '',
        e.left && !e.isDir ? new Date(e.left.modifiedMs).toISOString() : '',
        e.right && !e.isDir ? String(e.right.size) : '',
        e.right && !e.isDir ? new Date(e.right.modifiedMs).toISOString() : '',
        esc(e.detail ?? ''),
      ].join(','),
    );
  }
  return `\uFEFF${lines.join('\n')}\n`;
}


const RENAME_TEXT_SIMILARITY_MAX_BYTES = 256 * 1024;
const RENAME_TEXT_SIMILARITY_MAX_CANDIDATES = 64;
const RENAME_TEXT_SIMILARITY_THRESHOLD = 0.7;

function buildLineMultiset(text: string): { counts: Map<string, number>; total: number } {
  const counts = new Map<string, number>();
  let total = 0;
  for (const raw of text.split('\n')) {
    const line = raw.trim();
    if (!line) continue;
    counts.set(line, (counts.get(line) ?? 0) + 1);
    total++;
  }
  return { counts, total };
}

function lineMultisetSimilarity(
  a: { counts: Map<string, number>; total: number },
  b: { counts: Map<string, number>; total: number },
): number {
  if (a.total === 0 || b.total === 0) return 0;
  const [small, large] = a.counts.size <= b.counts.size ? [a.counts, b.counts] : [b.counts, a.counts];
  let common = 0;
  for (const [k, ca] of small.entries()) {
    const cb = large.get(k);
    if (cb) common += Math.min(ca, cb);
  }
  return (2 * common) / (a.total + b.total);
}

/**
 * Pairs `leftOrphan` and `rightOrphan` files with matching size & SHA-256 hash
 * (plus high-similarity small text files) into `status: 'renamed'` linked rows.
 */
async function detectRenamesWeb(
  entries: FolderEntryNode[],
  signal?: AbortSignal,
): Promise<number> {
  const leftBySize = new Map<number, number[]>();
  const rightBySize = new Map<number, number[]>();
  const leftOrphans: number[] = [];
  const rightOrphans: number[] = [];

  for (let i = 0; i < entries.length; i++) {
    const e = entries[i];
    if (e.isDir) continue;
    if (e.status === 'leftOrphan' && e.left) {
      leftOrphans.push(i);
      const list = leftBySize.get(e.left.size);
      if (list) list.push(i);
      else leftBySize.set(e.left.size, [i]);
    } else if (e.status === 'rightOrphan' && e.right) {
      rightOrphans.push(i);
      const list = rightBySize.get(e.right.size);
      if (list) list.push(i);
      else rightBySize.set(e.right.size, [i]);
    }
  }
  if (leftOrphans.length === 0 || rightOrphans.length === 0) return 0;

  const matchedLeft = new Set<number>();
  const matchedRight = new Set<number>();
  let totalPairs = 0;

  const linkPair = (li: number, ri: number, similarityPct?: number) => {
    const lNode = entries[li];
    const rNode = entries[ri];
    lNode.status = 'renamed';
    lNode.pairedRelPath = rNode.relPath;
    rNode.status = 'renamed';
    rNode.pairedRelPath = lNode.relPath;
    if (similarityPct != null && similarityPct < 100) {
      lNode.contentDiff = true;
      rNode.contentDiff = true;
      lNode.detail = trWeb(
        `重命名/移动 (相似 ${similarityPct}%) → ${rNode.relPath}`,
        `Renamed/Moved (${similarityPct}% similar) → ${rNode.relPath}`,
      );
      rNode.detail = trWeb(
        `重命名/移动 (相似 ${similarityPct}%) ← ${lNode.relPath}`,
        `Renamed/Moved (${similarityPct}% similar) ← ${lNode.relPath}`,
      );
    } else {
      lNode.contentDiff = false;
      rNode.contentDiff = false;
      lNode.detail = trWeb(`重命名/移动 → ${rNode.relPath}`, `Renamed/Moved → ${rNode.relPath}`);
      rNode.detail = trWeb(`重命名/移动 ← ${lNode.relPath}`, `Renamed/Moved ← ${lNode.relPath}`);
    }
    matchedLeft.add(li);
    matchedRight.add(ri);
    totalPairs++;
  };

  // Stage 1: Exact matching size + SHA-256 content hash
  for (const [size, lIndices] of leftBySize.entries()) {
    const rIndices = rightBySize.get(size);
    if (!rIndices || rIndices.length === 0) continue;
    if (signal?.aborted) throw createAbortError();

    let lSurviving = lIndices;
    let rSurviving = rIndices;

    // Fast pre-filter for large files before full hashing
    if (size > FINGERPRINT_THRESHOLD_BYTES) {
      const lFp = new Map<string, number[]>();
      const rFpSet = new Set<string>();
      const rFp = new Map<string, number[]>();
      for (const ri of rIndices) {
        try {
          const fp = await quickFingerprintFileWeb(entries[ri].right!.fullPath, size, signal);
          rFpSet.add(fp);
          const arr = rFp.get(fp);
          if (arr) arr.push(ri);
          else rFp.set(fp, [ri]);
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
        }
      }
      const nextL: number[] = [];
      const matchedFps = new Set<string>();
      for (const li of lIndices) {
        try {
          const fp = await quickFingerprintFileWeb(entries[li].left!.fullPath, size, signal);
          if (rFpSet.has(fp)) {
            matchedFps.add(fp);
            nextL.push(li);
            const arr = lFp.get(fp);
            if (arr) arr.push(li);
            else lFp.set(fp, [li]);
          }
        } catch (err) {
          if (err instanceof Error && err.name === 'AbortError') throw err;
        }
      }
      const nextR: number[] = [];
      for (const fp of matchedFps) {
        const arr = rFp.get(fp);
        if (arr) nextR.push(...arr);
      }
      lSurviving = nextL;
      rSurviving = nextR;
      if (lSurviving.length === 0 || rSurviving.length === 0) continue;
    }

    const leftBuckets = new Map<string, number[]>();
    const rightBuckets = new Map<string, number[]>();
    for (const li of lSurviving) {
      try {
        const hash =
          size === 0 ? '0' : await hashFileStreamingWeb(entries[li].left!.fullPath, size, signal);
        const arr = leftBuckets.get(hash);
        if (arr) arr.push(li);
        else leftBuckets.set(hash, [li]);
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }
    for (const ri of rSurviving) {
      try {
        const hash =
          size === 0 ? '0' : await hashFileStreamingWeb(entries[ri].right!.fullPath, size, signal);
        const arr = rightBuckets.get(hash);
        if (arr) arr.push(ri);
        else rightBuckets.set(hash, [ri]);
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }

    for (const [hash, lList] of leftBuckets.entries()) {
      const rList = rightBuckets.get(hash);
      if (!rList || rList.length === 0) continue;
      lList.sort((a, b) => entries[a].relPath.localeCompare(entries[b].relPath));
      rList.sort((a, b) => entries[a].relPath.localeCompare(entries[b].relPath));
      const rUsed = new Uint8Array(rList.length);
      const lUnmatched: number[] = [];

      // Pass 1: prefer identical filename (pure directory move) in O(K) via name->positions map
      const rByName = new Map<string, number[]>();
      for (let idx = 0; idx < rList.length; idx++) {
        const nm = entries[rList[idx]].name;
        const arr = rByName.get(nm);
        if (arr) arr.push(idx);
        else rByName.set(nm, [idx]);
      }
      const rNameCursor = new Map<string, number>();
      for (const li of lList) {
        const name = entries[li].name;
        const bucket = rByName.get(name);
        const cur = rNameCursor.get(name) ?? 0;
        if (bucket && cur < bucket.length) {
          const pos = bucket[cur];
          rNameCursor.set(name, cur + 1);
          rUsed[pos] = 1;
          linkPair(li, rList[pos]);
        } else {
          lUnmatched.push(li);
        }
      }
      // Pass 2: deterministic pairing for non-empty renamed files
      if (size > 0) {
        const rRem = rList.filter((_, idx) => !rUsed[idx]);
        const count = Math.min(lUnmatched.length, rRem.length);
        for (let k = 0; k < count; k++) {
          linkPair(lUnmatched[k], rRem[k]);
        }
      }
    }
  }

  // Stage 2: High-similarity text pairing for remaining small text orphans (renamed + edited)
  const remLeft = leftOrphans
    .filter(
      (idx) =>
        !matchedLeft.has(idx) &&
        (entries[idx].left?.size ?? 0) > 0 &&
        (entries[idx].left?.size ?? 0) <= RENAME_TEXT_SIMILARITY_MAX_BYTES &&
        !documentKindFromPath(entries[idx].name),
    )
    .slice(0, RENAME_TEXT_SIMILARITY_MAX_CANDIDATES);
  const remRight = rightOrphans
    .filter(
      (idx) =>
        !matchedRight.has(idx) &&
        (entries[idx].right?.size ?? 0) > 0 &&
        (entries[idx].right?.size ?? 0) <= RENAME_TEXT_SIMILARITY_MAX_BYTES &&
        !documentKindFromPath(entries[idx].name),
    )
    .slice(0, RENAME_TEXT_SIMILARITY_MAX_CANDIDATES);

  if (remLeft.length > 0 && remRight.length > 0) {
    interface TextCand {
      idx: number;
      size: number;
      ext: string;
      lines: { counts: Map<string, number>; total: number };
    }
    const extOf = (name: string) => {
      const dot = name.lastIndexOf('.');
      return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
    };
    const loadTextCand = async (idx: number, side: 'left' | 'right'): Promise<TextCand | null> => {
      if (signal?.aborted) throw createAbortError();
      const meta = side === 'left' ? entries[idx].left : entries[idx].right;
      if (!meta) return null;
      try {
        const bytes = await readRawBytesWeb(meta.fullPath);
        if (isProbablyBinary(bytes)) return null;
        const decoded = decodeTextWithEncoding(bytes);
        const lines = buildLineMultiset(decoded.text);
        if (lines.total < 2) return null;
        return { idx, size: meta.size, ext: extOf(entries[idx].name), lines };
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        return null;
      }
    };

    const lCands: TextCand[] = [];
    for (const idx of remLeft) {
      const c = await loadTextCand(idx, 'left');
      if (c) lCands.push(c);
    }
    const rCands: TextCand[] = [];
    for (const idx of remRight) {
      const c = await loadTextCand(idx, 'right');
      if (c) rCands.push(c);
    }

    const scored: Array<{ li: number; ri: number; sim: number; sameName: number; sameExt: number }> = [];
    for (const lc of lCands) {
      for (const rc of rCands) {
        const maxSz = Math.max(lc.size, rc.size);
        const minSz = Math.min(lc.size, rc.size);
        if (minSz * 2 < maxSz) continue;
        const sim = lineMultisetSimilarity(lc.lines, rc.lines);
        if (sim >= RENAME_TEXT_SIMILARITY_THRESHOLD) {
          scored.push({
            li: lc.idx,
            ri: rc.idx,
            sim,
            sameName: entries[lc.idx].name === entries[rc.idx].name ? 1 : 0,
            sameExt: lc.ext && lc.ext === rc.ext ? 1 : 0,
          });
        }
      }
    }
    scored.sort(
      (a, b) =>
        b.sim - a.sim ||
        b.sameName - a.sameName ||
        b.sameExt - a.sameExt ||
        entries[a.li].relPath.localeCompare(entries[b.li].relPath),
    );
    for (const pair of scored) {
      if (matchedLeft.has(pair.li) || matchedRight.has(pair.ri)) continue;
      linkPair(pair.li, pair.ri, Math.min(99, Math.round(pair.sim * 100)));
    }
  }

  return totalPairs;
}

export async function findDuplicateFilesWeb(root: string, signal?: AbortSignal): Promise<DuplicateGroup[]> {
  const checkAbort = () => {
    if (signal?.aborted) {
      const err = new Error('Aborted');
      err.name = 'AbortError';
      throw err;
    }
  };
  checkAbort();
  const { entries: map } = await scanFolderWeb(root, signal);
  checkAbort();
  const bySize = new Map<number, WebFsItem[]>();
  for (const item of map.values()) {
    if (item.isDir || item.size === 0) continue;
    const list = bySize.get(item.size);
    if (list) list.push(item);
    else bySize.set(item.size, [item]);
  }
  const groups: DuplicateGroup[] = [];
  for (const [size, items] of bySize.entries()) {
    checkAbort();
    if (items.length < 2) continue;

    // Stage 1: For large files (>64 KB), pre-filter by 24 KB head+mid+tail fingerprint
    let candidates = items;
    if (size > FINGERPRINT_THRESHOLD_BYTES) {
      const byFp = new Map<string, WebFsItem[]>();
      for (const item of items) {
        checkAbort();
        try {
          const fp = await quickFingerprintFileWeb(item.fullPath, size);
          const arr = byFp.get(fp);
          if (arr) arr.push(item);
          else byFp.set(fp, [item]);
        } catch {
          // skip unreadable file
        }
      }
      candidates = [];
      for (const bucket of byFp.values()) {
        if (bucket.length >= 2) candidates.push(...bucket);
      }
      if (candidates.length < 2) continue;
    }

    // Stage 2: Full streaming SHA-256 (supports >64 MB files cleanly via readFileSliceBase64)
    const byHash = new Map<string, string[]>();
    for (const item of candidates) {
      checkAbort();
      try {
        const hash = await hashFileStreamingWeb(item.fullPath, size, signal);
        const arr = byHash.get(hash);
        if (arr) arr.push(item.fullPath);
        else byHash.set(hash, [item.fullPath]);
      } catch {
        // skip unreadable file
      }
    }
    for (const [sha256, paths] of byHash.entries()) {
      if (paths.length >= 2) {
        paths.sort();
        groups.push({ sha256, size, paths });
      }
    }
  }
  groups.sort((a, b) => {
    const wa = a.size * (a.paths.length - 1);
    const wb = b.size * (b.paths.length - 1);
    return wb - wa || b.size - a.size;
  });
  return groups;
}

// ---------- HarmonyOS / Web Copy-To-Folder, Batch Rename & Snapshot Creation ----------

async function ensureNestedDirsWeb(rootDir: string, relDir: string): Promise<void> {
  const cleanRoot = rootDir.replace(/\/+$/, '');
  const parts = relDir.split('/').filter(Boolean);
  let cur = cleanRoot;
  for (const seg of parts) {
    try {
      await createDirPathWeb(cur, seg);
    } catch {
      // ignore if directory already exists
    }
    cur = `${cur}/${seg}`;
  }
}

/**
 * Copies selected relative entries into `targetDir`, preserving relative subdirectory layout.
 * Supports both 3-arg `(sourceRoot, targetRoot, relPaths)` and 4-arg
 * `(leftRoot, rightRoot, relPaths, targetDir)` calling conventions.
 */
export async function copyEntriesToFolderWeb(
  sourceRoot: string,
  targetRoot: string,
  relPaths: string[],
): Promise<CopyToFolderReport>;
export async function copyEntriesToFolderWeb(
  leftRoot: string,
  rightRoot: string | null | undefined,
  relPaths: string[],
  targetDir: string,
): Promise<CopyToFolderReport>;
export async function copyEntriesToFolderWeb(
  firstRoot: string,
  secondArg: string | null | undefined,
  relPaths: string[],
  fourthTargetDir?: string,
): Promise<CopyToFolderReport> {
  ensureDemoSeeded();
  const isFourArg = fourthTargetDir !== undefined;
  const rawTarget = isFourArg ? fourthTargetDir : String(secondArg ?? '');
  const cleanTarget = rawTarget.trim().replace(/\/+$/, '');
  const candidateRoots = isFourArg
    ? [firstRoot, secondArg ?? ''].map((r) => r.trim().replace(/\/+$/, '')).filter(Boolean)
    : [firstRoot.trim().replace(/\/+$/, '')].filter(Boolean);

  if (!cleanTarget) {
    throw new Error('目标文件夹不能为空 / Target folder cannot be empty');
  }
  if (candidateRoots.length === 0) {
    throw new Error('源文件夹不能为空 / Source folder cannot be empty');
  }
  for (const srcRoot of candidateRoots) {
    if (cleanTarget === srcRoot || cleanTarget.startsWith(`${srcRoot}/`)) {
      throw new Error(
        '目标文件夹不能位于源文件夹内部 / Target folder cannot be inside source folder',
      );
    }
  }

  const report: CopyToFolderReport = {
    targetRoot: cleanTarget,
    copiedFiles: 0,
    bytesCopied: 0,
    errors: [],
  };

  const harmony = getHarmonyBridge();
  // Pre-scan native/demo roots so we know which root owns each relative path cleanly
  const scannedRoots: Array<{ root: string; entries: Map<string, WebFsItem> }> = [];
  for (const root of candidateRoots) {
    try {
      const scan = await scanFolderWeb(root);
      scannedRoots.push({ root, entries: scan.entries });
    } catch {
      scannedRoots.push({ root, entries: new Map() });
    }
  }

  for (const rawRel of relPaths || []) {
    const rel = String(rawRel ?? '').trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
    if (!isSafeRelPath(rel)) {
      report.errors.push(`非法相对路径 / Unsafe relative path: ${rawRel}`);
      continue;
    }

    // Resolve the first source root containing `rel` (or fallback to first root directly)
    let chosenRoot = candidateRoots[0];
    let matchedItem: WebFsItem | undefined;
    for (const s of scannedRoots) {
      if (s.entries.has(rel)) {
        chosenRoot = s.root;
        matchedItem = s.entries.get(rel);
        break;
      }
    }

    const parentRel = rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '';
    const dstPath = `${cleanTarget}/${rel}`;

    try {
      if (parentRel && harmony && isNativeFsPath(cleanTarget)) {
        await ensureNestedDirsWeb(cleanTarget, parentRel);
      }

      if (matchedItem?.isDir) {
        if (harmony && isNativeFsPath(cleanTarget)) {
          await ensureNestedDirsWeb(cleanTarget, rel);
        }
        // Copy any direct/nested children under this directory
        const dirPrefix = `${rel}/`;
        const ownerScan = scannedRoots.find((s) => s.root === chosenRoot);
        if (ownerScan) {
          for (const child of ownerScan.entries.values()) {
            if (child.isDir || !child.relPath.startsWith(dirPrefix)) continue;
            const childDst = `${cleanTarget}/${child.relPath}`;
            const childParent = child.relPath.includes('/')
              ? child.relPath.slice(0, child.relPath.lastIndexOf('/'))
              : '';
            if (childParent && harmony && isNativeFsPath(cleanTarget)) {
              await ensureNestedDirsWeb(cleanTarget, childParent);
            }
            if (harmony && isNativeFsPath(child.fullPath) && isNativeFsPath(childDst)) {
              const ok = await harmony.copyFile(child.fullPath, childDst);
              if (!ok) throw new Error(`复制失败 / Copy failed: ${child.relPath}`);
              report.copiedFiles++;
              report.bytesCopied += child.size;
            } else {
              const bytes = await readFolderEntryBytesWeb(child.fullPath);
              await writeRawBytesWeb(childDst, bytes, false);
              report.copiedFiles++;
              report.bytesCopied += bytes.length;
            }
          }
        }
        continue;
      }

      if (isSupportedArchivePathWeb(chosenRoot)) {
        const bytes = await readArchiveEntryBytesWeb(chosenRoot, rel);
        await writeRawBytesWeb(dstPath, bytes, false);
        report.copiedFiles++;
        report.bytesCopied += bytes.length;
        continue;
      }

      const srcPath = matchedItem?.fullPath ?? `${chosenRoot}/${rel}`;
      if (harmony && isNativeFsPath(srcPath) && isNativeFsPath(dstPath)) {
        const ok = await harmony.copyFile(srcPath, dstPath);
        if (!ok) throw new Error('复制失败 / Copy failed');
        report.copiedFiles++;
        report.bytesCopied += matchedItem?.size ?? 0;
      } else {
        const bytes = await readFolderEntryBytesWeb(srcPath);
        await writeRawBytesWeb(dstPath, bytes, false);
        report.copiedFiles++;
        report.bytesCopied += bytes.length;
      }
    } catch (err) {
      report.errors.push(`${rel}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  return report;
}

export interface BatchRenamePlanItem {
  relPath: string;
  newName: string;
}

export type BatchRenamePlanInput =
  | BatchRenamePlanItem[]
  | { items: BatchRenamePlanItem[]; dryRun?: boolean };

function expandRenameSeqTokens(template: string, index: number): string {
  return template
    .split('{n:04}')
    .join(String(index).padStart(4, '0'))
    .split('{n:03}')
    .join(String(index).padStart(3, '0'))
    .split('{n:02}')
    .join(String(index).padStart(2, '0'))
    .split('{n}')
    .join(String(index));
}

function validateRenameLeafName(rawName: string): string | null {
  const clean = rawName.trim();
  if (!clean) return '新名称不能为空 / New name cannot be empty';
  if (clean === '.' || clean === '..') return '非法名称 / Invalid name';
  if (/[\\/\0]/.test(clean)) return '名称不能包含路径分隔符 / Name cannot contain path separators';
  return null;
}

function computeBatchNewNameWeb(
  oldName: string,
  opts: BatchRenameOptions,
  compiledRe: RegExp | null,
  seqIndex: number,
): string {
  const dot = oldName.lastIndexOf('.');
  const stem = dot > 0 ? oldName.slice(0, dot) : oldName;
  const ext = dot > 0 ? oldName.slice(dot) : '';
  const replExpanded = expandRenameSeqTokens(opts.replace || '', seqIndex);

  let base = stem;
  if (opts.find) {
    if (compiledRe) {
      base = opts.useRegex
        ? stem.replace(compiledRe, replExpanded)
        : stem.replace(compiledRe, () => replExpanded);
    } else if (opts.caseSensitive) {
      base = stem.split(opts.find).join(replExpanded);
    }
  }
  const pref = expandRenameSeqTokens(opts.prefix || '', seqIndex);
  const suff = expandRenameSeqTokens(opts.suffix || '', seqIndex);
  let full = `${pref}${base}${suff}${ext}`;
  if (opts.caseMode === 'lower') full = full.toLowerCase();
  else if (opts.caseMode === 'upper') full = full.toUpperCase();
  return full;
}

/**
 * Previews or executes a two-phase collision-safe batch rename under `rootDir` using
 * `renamePathWeb` (which delegates to HarmonyOS `renamePath` natively).
 * Supports both `(rootDir, relPaths, options: BatchRenameOptions)` and `(rootDir, plan)` signatures.
 */
export async function batchRenameEntriesWeb(
  rootDir: string,
  relPaths: string[],
  options: BatchRenameOptions,
): Promise<BatchRenameReport>;
export async function batchRenameEntriesWeb(
  rootDir: string,
  plan: BatchRenamePlanInput,
): Promise<BatchRenameReport>;
export async function batchRenameEntriesWeb(
  rootDir: string,
  relPathsOrPlan: string[] | BatchRenamePlanInput,
  maybeOptions?: BatchRenameOptions,
): Promise<BatchRenameReport> {
  ensureDemoSeeded();
  const cleanRoot = rootDir.trim().replace(/\/+$/, '');
  if (!cleanRoot) {
    throw new Error('根目录不能为空 / Root folder cannot be empty');
  }
  if (isFolderVirtualSourceWeb(cleanRoot)) {
    throw new Error('无法对只读压缩包或快照执行批量重命名 / Cannot batch rename inside read-only archive or snapshot');
  }

  let dryRun = false;
  const pairsInput: Array<{ relPath: string; oldName: string; newName: string }> = [];

  if (maybeOptions !== undefined && Array.isArray(relPathsOrPlan)) {
    const opts = maybeOptions;
    dryRun = Boolean(opts.dryRun);
    let compiledRe: RegExp | null = null;
    if (opts.find && (opts.useRegex || !opts.caseSensitive)) {
      if (opts.useRegex) {
        compiledRe = compileSafeRegex(opts.find, opts.caseSensitive ? 'g' : 'gi');
        if (!compiledRe) {
          throw new Error('无效或不安全的正则表达式 / Invalid or unsafe regular expression');
        }
      } else {
        const escaped = opts.find.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        compiledRe = new RegExp(escaped, 'gi');
      }
    }
    const startIdx = Math.max(1, Math.floor(opts.startIndex || 1));
    for (let i = 0; i < relPathsOrPlan.length; i++) {
      const rel = String(relPathsOrPlan[i] ?? '').trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
      const oldName = rel.includes('/') ? rel.slice(rel.lastIndexOf('/') + 1) : rel;
      const newName = computeBatchNewNameWeb(oldName, opts, compiledRe, startIdx + i);
      pairsInput.push({ relPath: rel, oldName, newName });
    }
  } else {
    const planItems: BatchRenamePlanItem[] = Array.isArray(relPathsOrPlan)
      ? (relPathsOrPlan as BatchRenamePlanItem[])
      : (relPathsOrPlan.items ?? []);
    dryRun = !Array.isArray(relPathsOrPlan) && Boolean(relPathsOrPlan.dryRun);
    for (const entry of planItems) {
      const rel = String(entry.relPath ?? '').trim().replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
      const oldName = rel.includes('/') ? rel.slice(rel.lastIndexOf('/') + 1) : rel;
      pairsInput.push({ relPath: rel, oldName, newName: String(entry.newName ?? '').trim() });
    }
  }

  // Scan existing entries under rootDir to detect missing sources & target collisions accurately
  const scan = await scanFolderWeb(cleanRoot);
  const existingKeysLower = new Set<string>();
  for (const rel of scan.entries.keys()) {
    existingKeysLower.add(rel.toLowerCase());
  }

  const items: BatchRenameItem[] = [];
  const plannedSourcesLower = new Set<string>();
  const plannedTargetsLower = new Set<string>();
  const resolvedPairs: Array<{ idx: number; srcPath: string; parentPath: string; oldName: string; newName: string; dstRel: string }> = [];

  for (let idx = 0; idx < pairsInput.length; idx++) {
    const { relPath, oldName, newName } = pairsInput[idx];
    const changed = newName !== oldName;
    let conflict: string | null = null;
    if (!isSafeRelPath(relPath)) {
      conflict = `非法相对路径 / Unsafe relative path: ${relPath}`;
    } else if (!scan.entries.has(relPath)) {
      conflict = '源路径不存在 / Source path does not exist';
    } else if (changed) {
      const nameErr = validateRenameLeafName(newName);
      if (nameErr) {
        conflict = nameErr;
      } else {
        const parentRel = relPath.includes('/') ? relPath.slice(0, relPath.lastIndexOf('/')) : '';
        const dstRel = parentRel ? `${parentRel}/${newName}` : newName;
        const dstKey = dstRel.toLowerCase();
        if (plannedTargetsLower.has(dstKey)) {
          conflict = `目标名称冲突 / Duplicate target name: ${newName}`;
        } else {
          plannedTargetsLower.add(dstKey);
          plannedSourcesLower.add(relPath.toLowerCase());
          const srcPath = `${cleanRoot}/${relPath}`;
          const parentPath = parentRel ? `${cleanRoot}/${parentRel}` : cleanRoot;
          resolvedPairs.push({ idx, srcPath, parentPath, oldName, newName, dstRel });
        }
      }
    }
    items.push({ relPath, oldName, newName, changed, conflict });
  }

  // Check collisions with pre-existing files not participating in this rename batch
  const executable: typeof resolvedPairs = [];
  for (const pair of resolvedPairs) {
    const dstKey = pair.dstRel.toLowerCase();
    const srcKey = items[pair.idx].relPath.toLowerCase();
    if (existingKeysLower.has(dstKey) && dstKey !== srcKey && !plannedSourcesLower.has(dstKey)) {
      items[pair.idx].conflict = `目标已存在 / Target already exists: ${pair.newName}`;
    } else {
      executable.push(pair);
    }
  }

  const conflictCount = items.filter((it) => it.conflict != null).length;
  const report: BatchRenameReport = {
    items,
    renamedCount: 0,
    conflictCount,
    dryRun,
    errors: [],
  };

  if (dryRun || conflictCount > 0 || executable.length === 0) {
    return report;
  }

  // Phase 1: move each source to a unique sibling temp name so swaps & case-only renames succeed
  const nonce = `${Date.now().toString(36)}-${Math.floor(Math.random() * 1e6).toString(36)}`;
  const staged: Array<{ idx: number; origName: string; tmpPath: string; newName: string }> = [];
  for (let seq = 0; seq < executable.length; seq++) {
    const pair = executable[seq];
    const tmpName = `.cleardiff-rename-${nonce}-${seq}.tmp`;
    try {
      const tmpPath = await renamePathWeb(pair.srcPath, tmpName);
      staged.push({ idx: pair.idx, origName: pair.oldName, tmpPath, newName: pair.newName });
    } catch (err) {
      // Roll back already-staged items in reverse order
      for (let k = staged.length - 1; k >= 0; k--) {
        try {
          await renamePathWeb(staged[k].tmpPath, staged[k].origName);
        } catch {
          // best-effort rollback
        }
      }
      report.errors.push(`${pair.oldName}: ${err instanceof Error ? err.message : String(err)}`);
      return report;
    }
  }

  // Phase 2: move staged temp paths to final target names
  for (const st of staged) {
    try {
      await renamePathWeb(st.tmpPath, st.newName);
      report.renamedCount++;
    } catch (err) {
      try {
        await renamePathWeb(st.tmpPath, st.origName);
      } catch {
        // best-effort rollback
      }
      report.errors.push(
        `${st.origName} -> ${st.newName}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  return report;
}

/** Captures a folder (or archive) into a `.cdsnap` compatible `FolderSnapshotWeb` object. */
export async function createFolderSnapshotWeb(
  root: string,
  includeHashes: boolean,
  opts: FolderCompareOptions,
  signal?: AbortSignal,
): Promise<FolderSnapshotWeb> {
  const { entries: scanned } = await scanFolderWeb(root, signal);
  const includeMasks = compileMaskList(opts.includeMasks ?? []);
  const excludeMasks = compileMaskList(opts.excludeMasks ?? []);
  const out: FolderSnapshotEntryWeb[] = [];

  for (const item of scanned.values()) {
    if (signal?.aborted || harmonyIsScanCancelled()) throw createAbortError();
    const parts = item.relPath.split('/');
    const depth = parts.length - 1;
    if (opts.maxDepth != null && depth >= opts.maxDepth) continue;
    const name = parts[parts.length - 1];
    if (excludeMasks.length > 0 && matchesCompiledMasks(item.relPath, name, excludeMasks)) continue;
    if (!item.isDir && includeMasks.length > 0 && !matchesCompiledMasks(item.relPath, name, includeMasks)) {
      continue;
    }
    let crc32: number | null = item.crc32 ?? null;
    let sha256: string | null = item.sha256 ?? null;
    if (includeHashes && !item.isDir && !item.isSnapshotEntry) {
      try {
        if (!sha256) {
          sha256 = item.fullPath.includes('!/')
            ? await sha256BytesWeb(await readFolderEntryBytesWeb(item.fullPath))
            : await hashFileStreamingWeb(item.fullPath, item.size, signal);
        }
        if (crc32 == null && item.size <= 16 * 1024 * 1024) {
          crc32 = computeCrc32Web(await readFolderEntryBytesWeb(item.fullPath));
        }
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }
    out.push({
      relPath: item.relPath,
      isDir: item.isDir,
      size: item.isDir ? 0 : item.size,
      modifiedMs: item.modifiedMs,
      ...(crc32 != null ? { crc32 } : {}),
      ...(sha256 ? { sha256 } : {}),
    });
  }
  out.sort((a, b) => (a.relPath < b.relPath ? -1 : a.relPath > b.relPath ? 1 : 0));
  return {
    format: SNAPSHOT_FORMAT_WEB,
    version: SNAPSHOT_VERSION_WEB,
    rootLabel: root,
    createdAt: new Date().toISOString(),
    includeHashes,
    entries: out,
  };
}

function validateMoveTargetPath(raw: string, label: string): string {
  const trimmed = (raw ?? '').trim().replace(/\\/g, '/');
  if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) {
    throw new Error(`${label}无效 / Invalid ${label}`);
  }
  if (trimmed.startsWith('git::') || trimmed.includes('!/')) {
    throw new Error('无法移动只读虚拟路径 / Cannot move read-only virtual path');
  }
  const withoutScheme = trimmed.startsWith('demo://') ? trimmed.slice('demo://'.length) : trimmed;
  const segs = withoutScheme.split('/');
  for (const seg of segs) {
    if (seg === '..' || seg === '.') {
      throw new Error(`${label}包含非法路径遍历 / ${label} contains unsafe path traversal`);
    }
  }
  const clean = trimmed.length > 1 ? trimmed.replace(/\/+$/, '') : trimmed;
  if (clean === '/' || clean === 'demo://') {
    throw new Error('出于安全原因，禁止移动根目录 / Refusing to move root directory');
  }
  return clean;
}

/**
 * Moves a file or directory across directories (B5) with strict root/self-descendant/traversal
 * safety guards. Uses direct native rename when moving within the same directory, and verified
 * copy + delete across directories or virtual/HarmonyOS mounts.
 */
export async function movePathWeb(src: string, dst: string): Promise<string> {
  ensureDemoSeeded();
  const cleanSrc = validateMoveTargetPath(src, '源路径');
  const cleanDst = validateMoveTargetPath(dst, '目标路径');
  if (cleanDst === cleanSrc || cleanDst.startsWith(`${cleanSrc}/`)) {
    throw new Error(
      '目标路径不能是源路径本身或其子目录 / Destination cannot be the source itself or inside it',
    );
  }

  const srcSlash = cleanSrc.lastIndexOf('/');
  const dstSlash = cleanDst.lastIndexOf('/');
  const srcParent = srcSlash > 0 ? cleanSrc.slice(0, srcSlash) : '';
  const dstParent = dstSlash > 0 ? cleanDst.slice(0, dstSlash) : '';
  const dstName = dstSlash >= 0 ? cleanDst.slice(dstSlash + 1) : cleanDst;
  if (!dstName) {
    throw new Error('目标名称不能为空 / Destination name cannot be empty');
  }

  // Fast path: same parent directory -> atomic rename
  if (srcParent === dstParent && !cleanSrc.startsWith('demo://') && !cleanDst.startsWith('demo://')) {
    return renamePathWeb(cleanSrc, dstName);
  }

  // Virtual demo:// filesystem move (file or whole directory subtree)
  if (cleanSrc.startsWith('demo://') && cleanDst.startsWith('demo://')) {
    if (DEMO_FILES.has(cleanSrc)) {
      const bytes = DEMO_FILES.get(cleanSrc)!;
      const mtime = DEMO_MTIMES.get(cleanSrc) ?? Date.now();
      DEMO_FILES.set(cleanDst, bytes);
      DEMO_MTIMES.set(cleanDst, mtime);
      DEMO_FILES.delete(cleanSrc);
      DEMO_MTIMES.delete(cleanSrc);
      return cleanDst;
    }
    const prefix = `${cleanSrc}/`;
    const matchedEntries: Array<[string, Uint8Array, number]> = [];
    for (const [k, v] of DEMO_FILES.entries()) {
      if (k.startsWith(prefix)) {
        matchedEntries.push([k, v, DEMO_MTIMES.get(k) ?? Date.now()]);
      }
    }
    if (matchedEntries.length === 0) {
      throw new Error(`未找到源路径 / Source path not found: ${cleanSrc}`);
    }
    for (const [oldKey, bytes, mtime] of matchedEntries) {
      const rel = oldKey.slice(prefix.length);
      DEMO_FILES.set(`${cleanDst}/${rel}`, bytes);
      DEMO_MTIMES.set(`${cleanDst}/${rel}`, mtime);
      DEMO_FILES.delete(oldKey);
      DEMO_MTIMES.delete(oldKey);
    }
    return cleanDst;
  }

  // Cross-directory move on HarmonyOS / web storage: copy -> verify -> remove source
  await copyPathWeb(cleanSrc, cleanDst);
  await deletePathWeb(cleanSrc);
  return cleanDst;
}

// ============================================================================
// Folder Insights (Duplicate Finder + Size / Extension / Largest-Dir Breakdown),
// Copy Folder Structure Only, & Self-Contained Sync Plan / Execution HTML Report
// ============================================================================

export interface FolderInsightInputEntryWeb {
  relPath: string;
  fullPath?: string;
  isDir?: boolean;
  size: number;
  modifiedMs?: number;
  sha256?: string | null;
  bytes?: Uint8Array | null;
  content?: string | null;
}

export interface DuplicateFileEntryWeb {
  side: 'left' | 'right';
  relPath: string;
  fullPath: string;
  modifiedMs: number;
}

export interface DuplicateFileGroupWeb {
  sha256: string;
  sizeBytes: number;
  wastedBytes: number;
  entries: DuplicateFileEntryWeb[];
}

export interface ExtensionSizeStatWeb {
  extension: string;
  fileCount: number;
  totalBytes: number;
  percent: number;
}

export interface LargestFileEntryWeb {
  side: 'left' | 'right';
  relPath: string;
  fullPath: string;
  sizeBytes: number;
}

export interface LargestDirEntryWeb {
  side: 'left' | 'right';
  relPath: string;
  fileCount: number;
  totalBytes: number;
}

export interface FolderInsightsReportWeb {
  totalFiles: number;
  totalBytes: number;
  leftBytes: number;
  rightBytes: number;
  duplicateGroups: DuplicateFileGroupWeb[];
  totalDuplicateFiles: number;
  totalWastedBytes: number;
  extensionBreakdown: ExtensionSizeStatWeb[];
  largestFiles: LargestFileEntryWeb[];
  largestDirs: LargestDirEntryWeb[];
}

export interface CopyStructureReportWeb {
  createdDirs: number;
  existingDirs: number;
  skippedSymlinks: number;
}

export interface SyncExecutionReportExtendedWeb extends SyncExecutionReport {
  verifiedFiles?: number;
  verificationFailures?: number;
  conflictCopiesCreated?: number;
}

function extractFileExtensionWeb(relPath: string): string {
  const clean = relPath.replace(/\\/g, '/');
  const slash = clean.lastIndexOf('/');
  const base = slash >= 0 ? clean.slice(slash + 1) : clean;
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot === base.length - 1) return '(no ext)';
  return base.slice(dot).toLowerCase();
}

function computeEntrySha256Sync(entry: FolderInsightInputEntryWeb): string | null {
  if (entry.sha256 && entry.sha256.trim()) {
    return entry.sha256.trim().toLowerCase();
  }
  if (entry.bytes instanceof Uint8Array) {
    const h = new StreamingSha256();
    h.update(entry.bytes);
    return h.digestHex();
  }
  if (typeof entry.content === 'string') {
    const h = new StreamingSha256();
    h.update(encUtf8(entry.content));
    return h.digestHex();
  }
  return null;
}

/**
 * Pure-TS folder insights analyzer: groups duplicate files by exact size + SHA-256 / content hash,
 * and computes extension size breakdown, largest files (top 50), and largest directories (top 30).
 */
export function analyzeFolderInsightsWeb(
  leftEntries: FolderInsightInputEntryWeb[],
  rightEntries: FolderInsightInputEntryWeb[] = [],
): FolderInsightsReportWeb {
  interface TaggedItem {
    side: 'left' | 'right';
    relPath: string;
    fullPath: string;
    size: number;
    modifiedMs: number;
    raw: FolderInsightInputEntryWeb;
  }

  const allFiles: TaggedItem[] = [];
  let leftBytes = 0;
  let rightBytes = 0;

  const collect = (list: FolderInsightInputEntryWeb[], side: 'left' | 'right') => {
    for (let i = 0; i < (list || []).length; i++) {
      const e = list[i];
      if (!e || e.isDir) continue;
      const rel = String(e.relPath ?? '').replace(/\\/g, '/').replace(/^\/+/, '');
      if (!rel) continue;
      const size = Math.max(0, Math.floor(Number(e.size) || 0));
      const fullPath = e.fullPath || rel;
      const modifiedMs = Number(e.modifiedMs) || 0;
      if (side === 'left') leftBytes += size;
      else rightBytes += size;
      allFiles.push({ side, relPath: rel, fullPath, size, modifiedMs, raw: e });
    }
  };

  collect(leftEntries, 'left');
  collect(rightEntries, 'right');

  const totalFiles = allFiles.length;
  const totalBytes = leftBytes + rightBytes;

  // 1. Group non-empty files by size first, then SHA-256 / content hash
  const bySize = new Map<number, TaggedItem[]>();
  const extMap = new Map<string, { fileCount: number; totalBytes: number }>();
  const dirMap = new Map<string, { side: 'left' | 'right'; relPath: string; fileCount: number; totalBytes: number }>();

  for (let i = 0; i < allFiles.length; i++) {
    const f = allFiles[i];
    if (f.size > 0) {
      let bucket = bySize.get(f.size);
      if (!bucket) {
        bucket = [];
        bySize.set(f.size, bucket);
      }
      bucket.push(f);
    }

    // Extension breakdown
    const ext = extractFileExtensionWeb(f.relPath);
    const exStat = extMap.get(ext);
    if (exStat) {
      exStat.fileCount++;
      exStat.totalBytes += f.size;
    } else {
      extMap.set(ext, { fileCount: 1, totalBytes: f.size });
    }

    // Ancestor directory breakdown
    const parts = f.relPath.split('/');
    if (parts.length <= 1) {
      const key = `${f.side}\0.`;
      const existing = dirMap.get(key);
      if (existing) {
        existing.fileCount++;
        existing.totalBytes += f.size;
      } else {
        dirMap.set(key, { side: f.side, relPath: '.', fileCount: 1, totalBytes: f.size });
      }
    } else {
      for (let d = 1; d < parts.length; d++) {
        const dirRel = parts.slice(0, d).join('/');
        const key = `${f.side}\0${dirRel}`;
        const existing = dirMap.get(key);
        if (existing) {
          existing.fileCount++;
          existing.totalBytes += f.size;
        } else {
          dirMap.set(key, { side: f.side, relPath: dirRel, fileCount: 1, totalBytes: f.size });
        }
      }
    }
  }

  const duplicateGroups: DuplicateFileGroupWeb[] = [];
  for (const [sizeBytes, candidates] of bySize.entries()) {
    if (candidates.length < 2) continue;
    const byHash = new Map<string, DuplicateFileEntryWeb[]>();
    for (const item of candidates) {
      const hash = computeEntrySha256Sync(item.raw);
      if (!hash) continue;
      let arr = byHash.get(hash);
      if (!arr) {
        arr = [];
        byHash.set(hash, arr);
      }
      arr.push({
        side: item.side,
        relPath: item.relPath,
        fullPath: item.fullPath,
        modifiedMs: item.modifiedMs,
      });
    }
    for (const [sha256, entries] of byHash.entries()) {
      if (entries.length < 2) continue;
      entries.sort((a, b) => (a.side !== b.side ? (a.side < b.side ? -1 : 1) : a.relPath.localeCompare(b.relPath)));
      duplicateGroups.push({
        sha256,
        sizeBytes,
        wastedBytes: sizeBytes * (entries.length - 1),
        entries,
      });
    }
  }

  duplicateGroups.sort(
    (a, b) =>
      b.wastedBytes - a.wastedBytes ||
      b.sizeBytes - a.sizeBytes ||
      (a.sha256 < b.sha256 ? -1 : a.sha256 > b.sha256 ? 1 : 0),
  );
  const cappedDupGroups = duplicateGroups.slice(0, 500);
  let totalDuplicateFiles = 0;
  let totalWastedBytes = 0;
  for (const g of duplicateGroups) {
    totalDuplicateFiles += g.entries.length - 1;
    totalWastedBytes += g.wastedBytes;
  }

  const extensionBreakdown: ExtensionSizeStatWeb[] = Array.from(extMap.entries())
    .map(([extension, st]) => ({
      extension,
      fileCount: st.fileCount,
      totalBytes: st.totalBytes,
      percent: totalBytes > 0 ? Math.round((st.totalBytes / totalBytes) * 10_000) / 100 : 0,
    }))
    .sort(
      (a, b) =>
        b.totalBytes - a.totalBytes ||
        b.fileCount - a.fileCount ||
        (a.extension < b.extension ? -1 : a.extension > b.extension ? 1 : 0),
    )
    .slice(0, 30);

  const largestFiles: LargestFileEntryWeb[] = allFiles
    .slice()
    .sort(
      (a, b) =>
        b.size - a.size ||
        (a.side !== b.side ? (a.side < b.side ? -1 : 1) : a.relPath.localeCompare(b.relPath)),
    )
    .slice(0, 50)
    .map((f) => ({
      side: f.side,
      relPath: f.relPath,
      fullPath: f.fullPath,
      sizeBytes: f.size,
    }));

  const largestDirs: LargestDirEntryWeb[] = Array.from(dirMap.values())
    .sort(
      (a, b) =>
        b.totalBytes - a.totalBytes ||
        b.fileCount - a.fileCount ||
        (a.side !== b.side ? (a.side < b.side ? -1 : 1) : a.relPath.localeCompare(b.relPath)),
    )
    .slice(0, 30);

  return {
    totalFiles,
    totalBytes,
    leftBytes,
    rightBytes,
    duplicateGroups: cappedDupGroups,
    totalDuplicateFiles,
    totalWastedBytes,
    extensionBreakdown,
    largestFiles,
    largestDirs,
  };
}

/**
 * Async folder-root wrapper that scans `leftRoot` and `rightRoot`, hashes size-colliding
 * files via streaming SHA-256, and returns a full `FolderInsightsReportWeb`.
 */
export async function analyzeFolderRootsInsightsWeb(
  leftRoot: string,
  rightRoot: string,
  maxFiles = 50_000,
  signal?: AbortSignal,
): Promise<FolderInsightsReportWeb> {
  const cap = Math.max(1, Math.min(200_000, Math.floor(Number(maxFiles) || 50_000)));
  const scanSide = async (root: string): Promise<FolderInsightInputEntryWeb[]> => {
    if (!root || !root.trim()) return [];
    const scan = await scanFolderWeb(root, signal);
    const out: FolderInsightInputEntryWeb[] = [];
    for (const item of scan.entries.values()) {
      if (item.isDir) continue;
      if (out.length >= cap) break;
      out.push({
        relPath: item.relPath,
        fullPath: item.fullPath,
        isDir: false,
        size: item.size,
        modifiedMs: item.modifiedMs,
        sha256: item.sha256 ?? null,
      });
    }
    return out;
  };

  const [leftList, rightList] = await Promise.all([scanSide(leftRoot), scanSide(rightRoot)]);

  // Compute SHA-256 ONLY for size-colliding files across both sides
  const bySize = new Map<number, FolderInsightInputEntryWeb[]>();
  for (const list of [leftList, rightList]) {
    for (const item of list) {
      if (item.size <= 0) continue;
      let bucket = bySize.get(item.size);
      if (!bucket) {
        bucket = [];
        bySize.set(item.size, bucket);
      }
      bucket.push(item);
    }
  }
  for (const [size, bucket] of bySize.entries()) {
    if (bucket.length < 2) continue;
    for (const item of bucket) {
      if (signal?.aborted) throw createAbortError();
      if (item.sha256) continue;
      try {
        item.sha256 =
          item.fullPath && item.fullPath.includes('!/')
            ? await sha256BytesWeb(await readFolderEntryBytesWeb(item.fullPath))
            : item.fullPath
              ? await hashFileStreamingWeb(item.fullPath, size, signal)
              : null;
      } catch (err) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
      }
    }
  }

  return analyzeFolderInsightsWeb(leftList, rightList);
}

/**
 * Mirrors only the directory hierarchy of `srcRoot` into `dstRoot` (up to `maxDepth`),
 * creating zero files and strictly rejecting path traversal or self-descendant targets.
 */
export async function copyFolderStructureOnlyWeb(
  srcRoot: string,
  dstRoot: string,
  maxDepth?: number | null,
  signal?: AbortSignal,
): Promise<CopyStructureReportWeb> {
  ensureDemoSeeded();
  const cleanSrc = (srcRoot ?? '').trim().replace(/\\/g, '/').replace(/\/+$/, '');
  const cleanDst = (dstRoot ?? '').trim().replace(/\\/g, '/').replace(/\/+$/, '');
  if (!cleanSrc || !cleanDst) {
    throw new Error('源文件夹和目标文件夹不能为空 / Source and destination folders are required');
  }
  if (cleanDst === cleanSrc || cleanDst.startsWith(`${cleanSrc}/`)) {
    throw new Error(
      '目标文件夹不能位于源文件夹内部 / Destination folder cannot be inside source folder',
    );
  }
  if (isFolderVirtualSourceWeb(cleanDst)) {
    throw new Error('无法写入只读压缩包或快照路径 / Cannot write into read-only archive or snapshot');
  }

  const [srcScan, dstScan] = await Promise.all([
    scanFolderWeb(cleanSrc, signal),
    scanFolderWeb(cleanDst, signal).catch(() => ({ entries: new Map<string, WebFsItem>(), truncated: false })),
  ]);

  const existingDirsSet = new Set<string>();
  for (const item of dstScan.entries.values()) {
    if (item.isDir) existingDirsSet.add(item.relPath);
  }

  const targetDirs = new Set<string>();
  for (const item of srcScan.entries.values()) {
    if (signal?.aborted || harmonyIsScanCancelled()) throw createAbortError();
    const rel = item.relPath.replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
    if (!isSafeRelPath(rel)) continue;
    const parts = rel.split('/');
    const dirLevels = item.isDir ? parts.length : parts.length - 1;
    for (let depth = 1; depth <= dirLevels; depth++) {
      if (maxDepth != null && depth > maxDepth) break;
      targetDirs.add(parts.slice(0, depth).join('/'));
    }
  }

  const sortedDirs = Array.from(targetDirs).sort(
    (a, b) => a.split('/').length - b.split('/').length || a.localeCompare(b),
  );

  let createdDirs = 0;
  let existingDirs = 0;

  for (const relDir of sortedDirs) {
    if (signal?.aborted || harmonyIsScanCancelled()) throw createAbortError();
    if (existingDirsSet.has(relDir)) {
      existingDirs++;
      continue;
    }
    const slash = relDir.lastIndexOf('/');
    const parent = slash >= 0 ? `${cleanDst}/${relDir.slice(0, slash)}` : cleanDst;
    const dirName = slash >= 0 ? relDir.slice(slash + 1) : relDir;
    await createDirPathWeb(parent, dirName);
    existingDirsSet.add(relDir);
    createdDirs++;
  }

  return {
    createdDirs,
    existingDirs,
    skippedSymlinks: 0,
  };
}

interface SyncReportLabels {
  title: string;
  preset: string;
  leftRoot: string;
  rightRoot: string;
  modeDryRun: string;
  modeExecuted: string;
  copyL2R: string;
  copyR2L: string;
  deleteLeft: string;
  deleteRight: string;
  conflicts: string;
  transferSize: string;
  executionHeading: string;
  copiedFiles: string;
  deletedItems: string;
  skippedItems: string;
  bytesTransferred: string;
  verifiedFiles: string;
  verifyFailures: string;
  errorsHeading: string;
  itemsHeading: string;
  colPath: string;
  colAction: string;
  colEnabled: string;
  colSize: string;
  colReason: string;
  yes: string;
  no: string;
  noItems: string;
  presetUpdateL2R: string;
  presetUpdateR2L: string;
  presetMirrorL2R: string;
  presetMirrorR2L: string;
  presetTwoWay: string;
}

const SYNC_REPORT_LABELS: Partial<Record<ReportLocaleCode, Partial<SyncReportLabels>>> & {
  en: SyncReportLabels;
} = {
  en: {
    title: 'ClearDiff Folder Sync Report',
    preset: 'Sync Preset',
    leftRoot: 'Left Folder',
    rightRoot: 'Right Folder',
    modeDryRun: 'Preview Plan (Dry Run)',
    modeExecuted: 'Execution Summary',
    copyL2R: 'Copy Left → Right',
    copyR2L: 'Copy Right → Left',
    deleteLeft: 'Delete Left',
    deleteRight: 'Delete Right',
    conflicts: 'Conflicts',
    transferSize: 'Planned Transfer',
    executionHeading: 'Execution Results',
    copiedFiles: 'Copied Files',
    deletedItems: 'Deleted Items',
    skippedItems: 'Skipped Items',
    bytesTransferred: 'Bytes Transferred',
    verifiedFiles: 'SHA-256 Verified',
    verifyFailures: 'Verification Failures',
    errorsHeading: 'Errors',
    itemsHeading: 'Sync Action Items',
    colPath: 'Relative Path',
    colAction: 'Action',
    colEnabled: 'Enabled',
    colSize: 'Size',
    colReason: 'Reason',
    yes: 'Yes',
    no: 'No',
    noItems: 'No sync actions required.',
    presetUpdateL2R: 'Update Left → Right',
    presetUpdateR2L: 'Update Right → Left',
    presetMirrorL2R: 'Mirror Left → Right',
    presetMirrorR2L: 'Mirror Right → Left',
    presetTwoWay: 'Two-Way Update',
  },
  'zh-CN': {
    title: 'ClearDiff 文件夹同步报告',
    preset: '同步方案',
    leftRoot: '左侧目录',
    rightRoot: '右侧目录',
    modeDryRun: '同步计划预览',
    modeExecuted: '同步执行报告',
    copyL2R: '复制到右侧',
    copyR2L: '复制到左侧',
    deleteLeft: '删除左侧',
    deleteRight: '删除右侧',
    conflicts: '冲突项',
    transferSize: '预计传输量',
    executionHeading: '执行结果摘要',
    copiedFiles: '已复制文件',
    deletedItems: '已删除项目',
    skippedItems: '已跳过项目',
    bytesTransferred: '已传输字节',
    verifiedFiles: '校验通过文件',
    verifyFailures: '校验失败数',
    errorsHeading: '错误列表',
    itemsHeading: '同步操作明细',
    colPath: '相对路径',
    colAction: '操作',
    colEnabled: '启用',
    colSize: '大小',
    colReason: '原因',
    yes: '是',
    no: '否',
    noItems: '无需执行同步操作。',
    presetUpdateL2R: '更新右侧 (左 → 右)',
    presetUpdateR2L: '更新左侧 (右 → 左)',
    presetMirrorL2R: '镜像同步到右侧',
    presetMirrorR2L: '镜像同步到左侧',
    presetTwoWay: '双向更新',
  },
  'zh-TW': {
    title: 'ClearDiff 資料夾同步報告',
    preset: '同步方案',
    leftRoot: '左側目錄',
    rightRoot: '右側目錄',
    modeDryRun: '同步計畫預覽',
    modeExecuted: '同步執行報告',
    copyL2R: '複製到右側',
    copyR2L: '複製到左側',
    deleteLeft: '刪除左側',
    deleteRight: '刪除右側',
    conflicts: '衝突項目',
    transferSize: '預計傳輸量',
    executionHeading: '執行結果摘要',
    copiedFiles: '已複製檔案',
    deletedItems: '已刪除項目',
    skippedItems: '已略過項目',
    bytesTransferred: '已傳輸位元組',
    verifiedFiles: '驗證通過檔案',
    verifyFailures: '驗證失敗數',
    errorsHeading: '錯誤清單',
    itemsHeading: '同步操作明細',
    colPath: '相對路徑',
    colAction: '操作',
    colEnabled: '啟用',
    colSize: '大小',
    colReason: '原因',
    yes: '是',
    no: '否',
    noItems: '無需執行同步操作。',
    presetUpdateL2R: '更新右側 (左 → 右)',
    presetUpdateR2L: '更新左側 (右 → 左)',
    presetMirrorL2R: '鏡像同步到右側',
    presetMirrorR2L: '鏡像同步到左側',
    presetTwoWay: '雙向更新',
  },
  ja: {
    title: 'ClearDiff フォルダ同期レポート',
    preset: '同期プリセット',
    leftRoot: '左フォルダ',
    rightRoot: '右フォルダ',
    modeDryRun: '同期プラン（プレビュー）',
    modeExecuted: '同期実行結果',
    copyL2R: '左 → 右 コピー',
    copyR2L: '右 → 左 コピー',
    deleteLeft: '左側を削除',
    deleteRight: '右側を削除',
    conflicts: '競合',
    transferSize: '転送予定サイズ',
    executionHeading: '実行サマリー',
    copiedFiles: 'コピー済みファイル',
    deletedItems: '削除済み項目',
    skippedItems: 'スキップ項目',
    bytesTransferred: '転送バイト数',
    verifiedFiles: '検証済みファイル',
    verifyFailures: '検証失敗',
    errorsHeading: 'エラー',
    itemsHeading: '同期アクション一覧',
    colPath: '相対パス',
    colAction: 'アクション',
    colEnabled: '有効',
    colSize: 'サイズ',
    colReason: '理由',
    yes: 'はい',
    no: 'いいえ',
    noItems: '同期アクションはありません。',
  },
  ko: {
    title: 'ClearDiff 폴더 동기화 보고서',
    preset: '동기화 프리셋',
    leftRoot: '왼쪽 폴더',
    rightRoot: '오른쪽 폴더',
    modeDryRun: '동기화 계획 (미리보기)',
    modeExecuted: '동기화 실행 결과',
    copyL2R: '왼쪽 → 오른쪽 복사',
    copyR2L: '오른쪽 → 왼쪽 복사',
    deleteLeft: '왼쪽 삭제',
    deleteRight: '오른쪽 삭제',
    conflicts: '충돌',
    transferSize: '예상 전송량',
    executionHeading: '실행 결과 요약',
    copiedFiles: '복사된 파일',
    deletedItems: '삭제된 항목',
    skippedItems: '건너뛴 항목',
    bytesTransferred: '전송된 바이트',
    verifiedFiles: '검증 완료 파일',
    verifyFailures: '검증 실패',
    errorsHeading: '오류',
    itemsHeading: '동기화 작업 목록',
    colPath: '상대 경로',
    colAction: '작업',
    colEnabled: '활성',
    colSize: '크기',
    colReason: '사유',
    yes: '예',
    no: '아니오',
    noItems: '동기화 작업이 없습니다.',
  },
  de: {
    title: 'ClearDiff Ordnersynchronisationsbericht',
    preset: 'Synchronisationsprofil',
    leftRoot: 'Linker Ordner',
    rightRoot: 'Rechter Ordner',
    modeDryRun: 'Vorschauplan',
    modeExecuted: 'Ausführungsbericht',
    copyL2R: 'Links → Rechts kopieren',
    copyR2L: 'Rechts → Links kopieren',
    deleteLeft: 'Links löschen',
    deleteRight: 'Rechts löschen',
    conflicts: 'Konflikte',
    transferSize: 'Geplante Übertragung',
    executionHeading: 'Ausführungsergebnisse',
    copiedFiles: 'Kopierte Dateien',
    deletedItems: 'Gelöschte Elemente',
    skippedItems: 'Übersprungene Elemente',
    bytesTransferred: 'Übertragene Bytes',
    verifiedFiles: 'Geprüfte Dateien',
    verifyFailures: 'Prüffehler',
    errorsHeading: 'Fehler',
    itemsHeading: 'Synchronisationsaktionen',
    colPath: 'Relativer Pfad',
    colAction: 'Aktion',
    colEnabled: 'Aktiv',
    colSize: 'Größe',
    colReason: 'Grund',
    yes: 'Ja',
    no: 'Nein',
    noItems: 'Keine Aktionen erforderlich.',
  },
  fr: {
    title: 'Rapport de synchronisation de dossiers ClearDiff',
    preset: 'Profil de synchronisation',
    leftRoot: 'Dossier gauche',
    rightRoot: 'Dossier droit',
    modeDryRun: 'Plan de synchronisation',
    modeExecuted: 'Rapport d’exécution',
    copyL2R: 'Copier gauche → droite',
    copyR2L: 'Copier droite → gauche',
    deleteLeft: 'Supprimer à gauche',
    deleteRight: 'Supprimer à droite',
    conflicts: 'Conflits',
    transferSize: 'Volume prévu',
    executionHeading: 'Résultats d’exécution',
    copiedFiles: 'Fichiers copiés',
    deletedItems: 'Éléments supprimés',
    skippedItems: 'Éléments ignorés',
    bytesTransferred: 'Octets transférés',
    verifiedFiles: 'Fichiers vérifiés',
    verifyFailures: 'Échecs de vérification',
    errorsHeading: 'Erreurs',
    itemsHeading: 'Actions de synchronisation',
    colPath: 'Chemin relatif',
    colAction: 'Action',
    colEnabled: 'Activé',
    colSize: 'Taille',
    colReason: 'Motif',
    yes: 'Oui',
    no: 'Non',
    noItems: 'Aucune action requise.',
  },
  es: {
    title: 'Informe de sincronización de carpetas ClearDiff',
    preset: 'Modo de sincronización',
    leftRoot: 'Carpeta izquierda',
    rightRoot: 'Carpeta derecha',
    modeDryRun: 'Plan de vista previa',
    modeExecuted: 'Resumen de ejecución',
    copyL2R: 'Copiar izq. → der.',
    copyR2L: 'Copiar der. → izq.',
    deleteLeft: 'Eliminar izquierda',
    deleteRight: 'Eliminar derecha',
    conflicts: 'Conflictos',
    transferSize: 'Transferencia prevista',
    executionHeading: 'Resultados de ejecución',
    copiedFiles: 'Archivos copiados',
    deletedItems: 'Elementos eliminados',
    skippedItems: 'Elementos omitidos',
    bytesTransferred: 'Bytes transferidos',
    verifiedFiles: 'Verificados',
    verifyFailures: 'Fallos de verificación',
    errorsHeading: 'Errores',
    itemsHeading: 'Elementos de sincronización',
    colPath: 'Ruta relativa',
    colAction: 'Acción',
    colEnabled: 'Activo',
    colSize: 'Tamaño',
    colReason: 'Motivo',
    yes: 'Sí',
    no: 'No',
    noItems: 'No se requieren acciones.',
  },
  pt: {
    title: 'Relatório de Sincronização de Pastas ClearDiff',
    preset: 'Modo de sincronização',
    leftRoot: 'Pasta esquerda',
    rightRoot: 'Pasta direita',
    modeDryRun: 'Plano de pré-visualização',
    modeExecuted: 'Resumo da execução',
    copyL2R: 'Copiar esq. → dir.',
    copyR2L: 'Copiar dir. → esq.',
    deleteLeft: 'Excluir esquerda',
    deleteRight: 'Excluir direita',
    conflicts: 'Conflitos',
    transferSize: 'Transferência prevista',
    executionHeading: 'Resultados da execução',
    copiedFiles: 'Arquivos copiados',
    deletedItems: 'Itens excluídos',
    skippedItems: 'Itens ignorados',
    bytesTransferred: 'Bytes transferidos',
    verifiedFiles: 'Verificados',
    verifyFailures: 'Falhas de verificação',
    errorsHeading: 'Erros',
    itemsHeading: 'Ações de sincronização',
    colPath: 'Caminho relativo',
    colAction: 'Ação',
    colEnabled: 'Ativo',
    colSize: 'Tamanho',
    colReason: 'Motivo',
    yes: 'Sim',
    no: 'Não',
    noItems: 'Nenhuma ação necessária.',
  },
  ru: {
    title: 'Отчёт синхронизации папок ClearDiff',
    preset: 'Режим синхронизации',
    leftRoot: 'Левая папка',
    rightRoot: 'Правая папка',
    modeDryRun: 'План синхронизации',
    modeExecuted: 'Результаты выполнения',
    copyL2R: 'Копировать слева → направо',
    copyR2L: 'Копировать справа → налево',
    deleteLeft: 'Удалить слева',
    deleteRight: 'Удалить справа',
    conflicts: 'Конфликты',
    transferSize: 'Объём передачи',
    executionHeading: 'Итоги выполнения',
    copiedFiles: 'Скопировано файлов',
    deletedItems: 'Удалено объектов',
    skippedItems: 'Пропущено',
    bytesTransferred: 'Передано байт',
    verifiedFiles: 'Проверено',
    verifyFailures: 'Ошибки проверки',
    errorsHeading: 'Ошибки',
    itemsHeading: 'Операции синхронизации',
    colPath: 'Относительный путь',
    colAction: 'Действие',
    colEnabled: 'Вкл.',
    colSize: 'Размер',
    colReason: 'Причина',
    yes: 'Да',
    no: 'Нет',
    noItems: 'Операции синхронизации не требуются.',
  },
  it: {
    title: 'Report sincronizzazione cartelle ClearDiff',
    preset: 'Modalità sincronizzazione',
    leftRoot: 'Cartella sinistra',
    rightRoot: 'Cartella destra',
    modeDryRun: 'Piano di anteprima',
    modeExecuted: 'Riepilogo esecuzione',
    copyL2R: 'Copia sinistra → destra',
    copyR2L: 'Copia destra → sinistra',
    deleteLeft: 'Elimina a sinistra',
    deleteRight: 'Elimina a destra',
    conflicts: 'Conflitti',
    transferSize: 'Trasferimento previsto',
    executionHeading: 'Risultati esecuzione',
    copiedFiles: 'File copiati',
    deletedItems: 'Elementi eliminati',
    skippedItems: 'Elementi ignorati',
    bytesTransferred: 'Byte trasferiti',
    verifiedFiles: 'Verificati',
    verifyFailures: 'Errori di verifica',
    errorsHeading: 'Errori',
    itemsHeading: 'Azioni di sincronizzazione',
    colPath: 'Percorso relativo',
    colAction: 'Azione',
    colEnabled: 'Attivo',
    colSize: 'Dimensione',
    colReason: 'Motivo',
    yes: 'Sì',
    no: 'No',
    noItems: 'Nessuna azione richiesta.',
  },
  nl: {
    title: 'ClearDiff Mapsynchronisatierapport',
    preset: 'Synchronisatieprofiel',
    leftRoot: 'Linkermap',
    rightRoot: 'Rechtermap',
    modeDryRun: 'Voorbeeldplan',
    modeExecuted: 'Uitvoeringsoverzicht',
    copyL2R: 'Kopieer links → rechts',
    copyR2L: 'Kopieer rechts → links',
    deleteLeft: 'Verwijder links',
    deleteRight: 'Verwijder rechts',
    conflicts: 'Conflicten',
    transferSize: 'Geplande overdracht',
    executionHeading: 'Uitvoeringsresultaten',
    copiedFiles: 'Gekopieerde bestanden',
    deletedItems: 'Verwijderde items',
    skippedItems: 'Overgeslagen items',
    bytesTransferred: 'Overgedragen bytes',
    verifiedFiles: 'Geverifieerd',
    verifyFailures: 'Verificatiefouten',
    errorsHeading: 'Fouten',
    itemsHeading: 'Synchronisatieacties',
    colPath: 'Relatief pad',
    colAction: 'Actie',
    colEnabled: 'Ingeschakeld',
    colSize: 'Grootte',
    colReason: 'Reden',
    yes: 'Ja',
    no: 'Nee',
    noItems: 'Geen synchronisatieacties nodig.',
  },
  tr: {
    title: 'ClearDiff Klasör Eşitleme Raporu',
    preset: 'Eşitleme Ön Ayarı',
    leftRoot: 'Sol Klasör',
    rightRoot: 'Sağ Klasör',
    modeDryRun: 'Önizleme Planı',
    modeExecuted: 'Yürütme Özeti',
    copyL2R: 'Soldan Sağa Kopyala',
    copyR2L: 'Sağdan Sola Kopyala',
    deleteLeft: 'Soldan Sil',
    deleteRight: 'Sağdan Sil',
    conflicts: 'Çakışmalar',
    transferSize: 'Planlanan Aktarım',
    executionHeading: 'Yürütme Sonuçları',
    copiedFiles: 'Kopyalanan Dosyalar',
    deletedItems: 'Silinen Öğeler',
    skippedItems: 'Atlanan Öğeler',
    bytesTransferred: 'Aktarılan Bayt',
    verifiedFiles: 'Doğrulanan Dosyalar',
    verifyFailures: 'Doğrulama Hataları',
    errorsHeading: 'Hatalar',
    itemsHeading: 'Eşitleme İşlemleri',
    colPath: 'Göreli Yol',
    colAction: 'İşlem',
    colEnabled: 'Etkin',
    colSize: 'Boyut',
    colReason: 'Neden',
    yes: 'Evet',
    no: 'Hayır',
    noItems: 'Eşitleme işlemi gerekmiyor.',
  },
  id: {
    title: 'Laporan Sinkronisasi Folder ClearDiff',
    preset: 'Mode Sinkronisasi',
    leftRoot: 'Folder Kiri',
    rightRoot: 'Folder Kanan',
    modeDryRun: 'Pratinjau Rencana',
    modeExecuted: 'Ringkasan Eksekusi',
    copyL2R: 'Salin Kiri → Kanan',
    copyR2L: 'Salin Kanan → Kiri',
    deleteLeft: 'Hapus Kiri',
    deleteRight: 'Hapus Kanan',
    conflicts: 'Konflik',
    transferSize: 'Perkiraan Transfer',
    executionHeading: 'Hasil Eksekusi',
    copiedFiles: 'Berkas Disalin',
    deletedItems: 'Item Dihapus',
    skippedItems: 'Item Dilewati',
    bytesTransferred: 'Byte Ditransfer',
    verifiedFiles: 'Terverifikasi',
    verifyFailures: 'Gagal Verifikasi',
    errorsHeading: 'Kesalahan',
    itemsHeading: 'Daftar Tindakan Sinkronisasi',
    colPath: 'Jalur Relatif',
    colAction: 'Tindakan',
    colEnabled: 'Aktif',
    colSize: 'Ukuran',
    colReason: 'Alasan',
    yes: 'Ya',
    no: 'Tidak',
    noItems: 'Tidak ada tindakan sinkronisasi.',
  },
  vi: {
    title: 'Báo cáo đồng bộ thư mục ClearDiff',
    preset: 'Chế độ đồng bộ',
    leftRoot: 'Thư mục trái',
    rightRoot: 'Thư mục phải',
    modeDryRun: 'Kế hoạch xem trước',
    modeExecuted: 'Kết quả thực thi',
    copyL2R: 'Sao chép trái → phải',
    copyR2L: 'Sao chép phải → trái',
    deleteLeft: 'Xóa bên trái',
    deleteRight: 'Xóa bên phải',
    conflicts: 'Xung đột',
    transferSize: 'Dung lượng dự kiến',
    executionHeading: 'Tóm tắt thực thi',
    copiedFiles: 'Tệp đã sao chép',
    deletedItems: 'Mục đã xóa',
    skippedItems: 'Mục bỏ qua',
    bytesTransferred: 'Dung lượng đã truyền',
    verifiedFiles: 'Đã xác minh',
    verifyFailures: 'Lỗi xác minh',
    errorsHeading: 'Lỗi',
    itemsHeading: 'Chi tiết thao tác đồng bộ',
    colPath: 'Đường dẫn tương đối',
    colAction: 'Thao tác',
    colEnabled: 'Bật',
    colSize: 'Kích thước',
    colReason: 'Lý do',
    yes: 'Có',
    no: 'Không',
    noItems: 'Không cần thao tác đồng bộ.',
  },
  ar: {
    title: 'تقرير مزامنة المجلدات ClearDiff',
    preset: 'نمط المزامنة',
    leftRoot: 'المجلد الأيسر',
    rightRoot: 'المجلد الأيمن',
    modeDryRun: 'خطة معاينة',
    modeExecuted: 'ملخص التنفيذ',
    copyL2R: 'نسخ يسار ← يمين',
    copyR2L: 'نسخ يمين ← يسار',
    deleteLeft: 'حذف من اليسار',
    deleteRight: 'حذف من اليمين',
    conflicts: 'التعارضات',
    transferSize: 'الحجم المتوقع',
    executionHeading: 'نتائج التنفيذ',
    copiedFiles: 'الملفات المنسوخة',
    deletedItems: 'العناصر المحذوفة',
    skippedItems: 'العناصر المتخطاة',
    bytesTransferred: 'البيانات المنقولة',
    verifiedFiles: 'ملفات موثقة',
    verifyFailures: 'أخطاء التحقق',
    errorsHeading: 'الأخطاء',
    itemsHeading: 'عمليات المزامنة',
    colPath: 'المسار النسبي',
    colAction: 'الإجراء',
    colEnabled: 'مفعّل',
    colSize: 'الحجم',
    colReason: 'السبب',
    yes: 'نعم',
    no: 'لا',
    noItems: 'لا توجد عمليات مزامنة مطلوبة.',
  },
  hi: {
    title: 'ClearDiff फ़ोल्डर सिंक रिपोर्ट',
    preset: 'सिंक प्रीसेट',
    leftRoot: 'बायाँ फ़ोल्डर',
    rightRoot: 'दायाँ फ़ोल्डर',
    modeDryRun: 'पूर्वावलोकन योजना',
    modeExecuted: 'निष्पादन सारांश',
    copyL2R: 'बाएँ → दाएँ कॉपी',
    copyR2L: 'दाएँ → बाएँ कॉपी',
    deleteLeft: 'बाएँ हटाएँ',
    deleteRight: 'दाएँ हटाएँ',
    conflicts: 'विरोध',
    transferSize: 'अनुमानित स्थानांतरण',
    executionHeading: 'निष्पादन परिणाम',
    copiedFiles: 'कॉपी की गई फ़ाइलें',
    deletedItems: 'हटाए गए आइटम',
    skippedItems: 'छोड़े गए आइटम',
    bytesTransferred: 'स्थानांतरित बाइट्स',
    verifiedFiles: 'सत्यापित फ़ाइलें',
    verifyFailures: 'सत्यापन विफलताएँ',
    errorsHeading: 'त्रुटियाँ',
    itemsHeading: 'सिंक क्रियाएँ',
    colPath: 'सापेक्ष पथ',
    colAction: 'क्रिया',
    colEnabled: 'सक्रिय',
    colSize: 'आकार',
    colReason: 'कारण',
    yes: 'हाँ',
    no: 'नहीं',
    noItems: 'कोई सिंक क्रिया आवश्यक नहीं है।',
  },
  bn: {
    title: 'ClearDiff ফোল্ডার সিঙ্ক রিপোর্ট',
    preset: 'সিঙ্ক প্রিসেট',
    leftRoot: 'বাম ফোল্ডার',
    rightRoot: 'ডান ফোল্ডার',
    modeDryRun: 'পূর্বরূপ পরিকল্পনা',
    modeExecuted: 'সম্পাদনের সারাংশ',
    copyL2R: 'বাম → ডান কপি',
    copyR2L: 'ডান → বাম কপি',
    deleteLeft: 'বামে মুছুন',
    deleteRight: 'ডানে মুছুন',
    conflicts: 'দ্বন্দ্ব',
    transferSize: 'পরিকল্পিত স্থানান্তর',
    executionHeading: 'সম্পাদনের ফলাফল',
    copiedFiles: 'কপি করা ফাইল',
    deletedItems: 'মুছে ফেলা আইটেম',
    skippedItems: 'বাদ দেওয়া আইটেম',
    bytesTransferred: 'স্থানান্তরিত বাইট',
    verifiedFiles: 'যাচাইকৃত ফাইল',
    verifyFailures: 'যাচাই ব্যর্থতা',
    errorsHeading: 'ত্রুটি',
    itemsHeading: 'সিঙ্ক কার্যক্রম',
    colPath: 'আপেক্ষিক পথ',
    colAction: 'কার্যক্রম',
    colEnabled: 'সক্রিয়',
    colSize: 'আকার',
    colReason: 'কারণ',
    yes: 'হ্যাঁ',
    no: 'না',
    noItems: 'কোনো সিঙ্ক কার্যক্রম প্রয়োজন নেই।',
  },
};

function presetDisplayLabel(preset: SyncPreset, lbl: SyncReportLabels): string {
  switch (preset) {
    case 'updateLeftToRight':
      return lbl.presetUpdateL2R;
    case 'updateRightToLeft':
      return lbl.presetUpdateR2L;
    case 'mirrorLeftToRight':
      return lbl.presetMirrorL2R;
    case 'mirrorRightToLeft':
      return lbl.presetMirrorR2L;
    case 'twoWayUpdate':
      return lbl.presetTwoWay;
    default:
      return String(preset);
  }
}

/**
 * Generates a self-contained, print-friendly, XSS-safe single-file HTML report
 * for a folder sync plan (dry-run preview) or completed execution report.
 */
export function exportSyncPlanHtmlWeb(
  plan: SyncPlan,
  report?: SyncExecutionReportExtendedWeb | null,
  locale?: string,
): string {
  const resolved = resolveReportLocaleWeb(locale);
  const lbl = pickLocaleStrings(SYNC_REPORT_LABELS, resolved.code);
  const modeLabel = report ? lbl.modeExecuted : lbl.modeDryRun;
  const presetText = presetDisplayLabel(plan.preset, lbl);

  let execSection = '';
  if (report) {
    const errorsList =
      Array.isArray(report.errors) && report.errors.length > 0
        ? `<div class="err-box"><h3>${escapeHtmlWeb(lbl.errorsHeading)} (${report.errors.length})</h3><ul>${report.errors.map((e) => `<li>${escapeHtmlWeb(e)}</li>`).join('')}</ul></div>`
        : '';
    const verifyCards =
      report.verifiedFiles != null || report.verificationFailures != null
        ? `<div class="card ok"><div class="val">${report.verifiedFiles ?? 0}</div><div class="lbl">${escapeHtmlWeb(lbl.verifiedFiles)}</div></div><div class="card ${(report.verificationFailures ?? 0) > 0 ? 'warn' : ''}"><div class="val">${report.verificationFailures ?? 0}</div><div class="lbl">${escapeHtmlWeb(lbl.verifyFailures)}</div></div>`
        : '';
    execSection = `<section class="panel"><h2>${escapeHtmlWeb(lbl.executionHeading)}</h2><div class="cards"><div class="card ok"><div class="val">${report.copiedFiles}</div><div class="lbl">${escapeHtmlWeb(lbl.copiedFiles)}</div></div><div class="card del"><div class="val">${report.deletedItems}</div><div class="lbl">${escapeHtmlWeb(lbl.deletedItems)}</div></div><div class="card"><div class="val">${report.skippedItems}</div><div class="lbl">${escapeHtmlWeb(lbl.skippedItems)}</div></div><div class="card"><div class="val">${escapeHtmlWeb(formatBytesCompactWeb(report.bytesTransferred))}</div><div class="lbl">${escapeHtmlWeb(lbl.bytesTransferred)}</div></div>${verifyCards}</div>${errorsList}</section>`;
  }

  const items = Array.isArray(plan.items) ? plan.items : [];
  const itemsBody =
    items.length > 0
      ? items
          .map(
            (it) =>
              `<tr class="act-${escapeHtmlWeb(it.action)}"><td class="mono">${escapeHtmlWeb(it.relPath)}</td><td><span class="pill pill-${escapeHtmlWeb(it.action)}">${escapeHtmlWeb(it.action)}</span></td><td>${escapeHtmlWeb(it.enabled ? lbl.yes : lbl.no)}</td><td>${escapeHtmlWeb(formatBytesCompactWeb(it.size))}</td><td>${escapeHtmlWeb(it.reason)}</td></tr>`,
          )
          .join('\n')
      : `<tr><td colspan="5" class="empty">${escapeHtmlWeb(lbl.noItems)}</td></tr>`;

  return `<!DOCTYPE html>
<html lang="${resolved.htmlLang}" dir="${resolved.htmlDir}">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtmlWeb(lbl.title)}</title>
<style>
:root{--bg:#f8fafc;--card:#ffffff;--ink:#0f172a;--muted:#64748b;--border:#e2e8f0;--ok-bg:#dcfce7;--ok-ink:#166534;--del-bg:#fee2e2;--del-ink:#991b1b;--warn-bg:#fef3c7;--warn-ink:#92400e;--info-bg:#dbeafe;--info-ink:#1e40af}
@media (prefers-color-scheme:dark){:root{--bg:#111318;--card:#181b22;--ink:#e2e8f0;--muted:#94a3b8;--border:#2b3040;--ok-bg:rgba(34,197,94,.2);--ok-ink:#86efac;--del-bg:rgba(239,68,68,.2);--del-ink:#fca5a5;--warn-bg:rgba(245,158,11,.2);--warn-ink:#fcd34d;--info-bg:rgba(59,130,246,.2);--info-ink:#93c5fd}}
*{box-sizing:border-box}
body{margin:0;padding:24px;background:var(--bg);color:var(--ink);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;line-height:1.5}
.wrap{max-width:1200px;margin:0 auto}
header,.panel{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:18px 22px;margin-bottom:16px}
.top{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;margin-bottom:12px}
h1{margin:0;font-size:20px}
h2{margin:0 0 12px 0;font-size:16px}
.mode{padding:4px 12px;border-radius:999px;font-size:12px;font-weight:700;background:var(--info-bg);color:var(--info-ink)}
.meta{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:6px 16px;font-size:13px;color:var(--muted);margin-bottom:14px}
.meta strong{color:var(--ink)}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:10px}
.card{padding:10px 12px;border:1px solid var(--border);border-radius:8px;background:var(--bg)}
.card .val{font-size:18px;font-weight:700}
.card .lbl{font-size:12px;color:var(--muted)}
.card.ok .val{color:var(--ok-ink)}
.card.del .val{color:var(--del-ink)}
.card.warn .val{color:var(--warn-ink)}
table{width:100%;border-collapse:collapse;font-size:12.5px}
th,td{border:1px solid var(--border);padding:6px 9px;text-align:left;vertical-align:top;word-break:break-word}
th{background:var(--bg)}
.mono{font-family:ui-monospace,SFMono-Regular,Consolas,monospace}
.pill{display:inline-block;padding:2px 8px;border-radius:999px;font-size:11.5px;font-weight:600}
.pill-copyLeftToRight,.pill-copyRightToLeft{background:var(--ok-bg);color:var(--ok-ink)}
.pill-deleteLeft,.pill-deleteRight{background:var(--del-bg);color:var(--del-ink)}
.pill-conflict{background:var(--warn-bg);color:var(--warn-ink)}
.pill-skip{background:var(--bg);color:var(--muted)}
.empty{text-align:center;color:var(--muted);padding:18px}
.err-box{margin-top:12px;padding:12px 14px;border:1px solid var(--del-ink);border-radius:8px;background:var(--del-bg);color:var(--del-ink)}
.err-box h3{margin:0 0 6px 0;font-size:13.5px}
.err-box ul{margin:0;padding-left:20px;font-size:12.5px}
@media print{body{background:#fff;color:#000;padding:0}header,.panel{border-color:#cbd5e1}}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div class="top">
      <h1>${escapeHtmlWeb(lbl.title)}</h1>
      <span class="mode">${escapeHtmlWeb(modeLabel)}</span>
    </div>
    <div class="meta">
      <div><strong>${escapeHtmlWeb(lbl.preset)}:</strong> ${escapeHtmlWeb(presetText)}</div>
      <div><strong>${escapeHtmlWeb(lbl.leftRoot)}:</strong> ${escapeHtmlWeb(plan.leftRoot)}</div>
      <div><strong>${escapeHtmlWeb(lbl.rightRoot)}:</strong> ${escapeHtmlWeb(plan.rightRoot)}</div>
    </div>
    <div class="cards">
      <div class="card ok"><div class="val">${plan.copyToRightCount}</div><div class="lbl">${escapeHtmlWeb(lbl.copyL2R)}</div></div>
      <div class="card ok"><div class="val">${plan.copyToLeftCount}</div><div class="lbl">${escapeHtmlWeb(lbl.copyR2L)}</div></div>
      <div class="card del"><div class="val">${plan.deleteLeftCount}</div><div class="lbl">${escapeHtmlWeb(lbl.deleteLeft)}</div></div>
      <div class="card del"><div class="val">${plan.deleteRightCount}</div><div class="lbl">${escapeHtmlWeb(lbl.deleteRight)}</div></div>
      <div class="card ${plan.conflictCount > 0 ? 'warn' : ''}"><div class="val">${plan.conflictCount}</div><div class="lbl">${escapeHtmlWeb(lbl.conflicts)}</div></div>
      <div class="card"><div class="val">${escapeHtmlWeb(formatBytesCompactWeb(plan.totalTransferBytes))}</div><div class="lbl">${escapeHtmlWeb(lbl.transferSize)}</div></div>
    </div>
  </header>
  ${execSection}
  <section class="panel">
    <h2>${escapeHtmlWeb(lbl.itemsHeading)} (${items.length})</h2>
    <table>
      <thead><tr><th>${escapeHtmlWeb(lbl.colPath)}</th><th>${escapeHtmlWeb(lbl.colAction)}</th><th>${escapeHtmlWeb(lbl.colEnabled)}</th><th>${escapeHtmlWeb(lbl.colSize)}</th><th>${escapeHtmlWeb(lbl.colReason)}</th></tr></thead>
      <tbody>
${itemsBody}
      </tbody>
    </table>
  </section>
</div>
</body>
</html>`;
}

// ============================================================================
// Stateful 2-Way Folder Sync Database & Planner (`.cdsyncdb` parity)
// ============================================================================

export const SYNC_STATE_DB_VERSION_WEB = 1;
export const DEFAULT_STATE_MTIME_TOLERANCE_MS_WEB = 2_000;

export interface SyncStateEntryWeb {
  relPath: string;
  isDir: boolean;
  size: number;
  mtimeMs: number;
  sha256?: string | null;
}

export interface SyncStateDbWeb {
  version: number;
  leftRoot: string;
  rightRoot: string;
  updatedAtMs: number;
  entries: Record<string, SyncStateEntryWeb>;
}

function syncEntryMatchesMetaWeb(
  prev: SyncStateEntryWeb,
  meta: { isDir: boolean; size: number; modifiedMs: number },
  toleranceMs = DEFAULT_STATE_MTIME_TOLERANCE_MS_WEB,
): boolean {
  if (prev.isDir !== meta.isDir) return false;
  if (prev.isDir) return true;
  if (prev.size !== meta.size) return false;
  const tol = Math.max(0, toleranceMs);
  return Math.abs(meta.modifiedMs - prev.mtimeMs) <= tol;
}

/**
 * Builds a fresh `SyncStateDbWeb` baseline snapshot from all paired synchronized entries
 * in `compare` (all paired directories and paired files with `status === 'same'`).
 */
export function buildSyncStateDbFromCompareWeb(compare: FolderCompareResult): SyncStateDbWeb {
  const collected: SyncStateEntryWeb[] = [];
  for (const node of compare.entries) {
    if (node.manuallyIgnored) continue;
    const left = node.left;
    const right = node.right;
    if (!left || !right) continue;
    if (left.isDir !== right.isDir) continue;

    if (left.isDir) {
      collected.push({
        relPath: node.relPath,
        isDir: true,
        size: 0,
        mtimeMs: Math.max(left.modifiedMs, right.modifiedMs),
      });
    } else if (node.status === 'same') {
      collected.push({
        relPath: node.relPath,
        isDir: false,
        size: left.size,
        mtimeMs: Math.max(left.modifiedMs, right.modifiedMs),
      });
    }
  }

  collected.sort((a, b) => (a.relPath < b.relPath ? -1 : a.relPath > b.relPath ? 1 : 0));
  const entries: Record<string, SyncStateEntryWeb> = {};
  for (const item of collected) {
    entries[item.relPath] = item;
  }

  return {
    version: SYNC_STATE_DB_VERSION_WEB,
    leftRoot: compare.leftRoot,
    rightRoot: compare.rightRoot,
    updatedAtMs: Date.now(),
    entries,
  };
}

/**
 * Plans a stateful two-way folder synchronization against an optional persisted baseline
 * (`prevDb`). Distinguishes deletions from new creations (propagating deletions instead of
 * resurrecting deleted files) and flags delete-vs-modify or dual-modify conflicts.
 */
export function planStatefulTwoWaySyncWeb(
  compare: FolderCompareResult,
  prevDb?: SyncStateDbWeb | null,
): SyncPlan {
  const items: SyncActionItem[] = [];
  let copyToRightCount = 0;
  let copyToLeftCount = 0;
  let deleteLeftCount = 0;
  let deleteRightCount = 0;
  let conflictCount = 0;
  let totalTransferBytes = 0;
  const isTruncated = Boolean(compare.truncated);

  const recordAction = (
    relPath: string,
    isDir: boolean,
    action: SyncActionKind,
    size: number,
    reason: string,
  ) => {
    if (action === 'copyLeftToRight') {
      copyToRightCount++;
      totalTransferBytes += size;
    } else if (action === 'copyRightToLeft') {
      copyToLeftCount++;
      totalTransferBytes += size;
    } else if (action === 'deleteLeft') {
      deleteLeftCount++;
    } else if (action === 'deleteRight') {
      deleteRightCount++;
    } else if (action === 'conflict') {
      conflictCount++;
    }
    items.push({
      relPath,
      isDir,
      action,
      enabled: action !== 'conflict' && action !== 'skip',
      size,
      reason,
    });
  };

  for (const entry of compare.entries) {
    if (entry.manuallyIgnored) continue;

    if (entry.left && entry.right && entry.left.isDir !== entry.right.isDir) {
      recordAction(
        entry.relPath,
        false,
        'conflict',
        Math.max(entry.left.size, entry.right.size),
        '类型冲突（文件 vs 文件夹）/ Type conflict (file vs folder)',
      );
      continue;
    }

    const prevEntry =
      prevDb && prevDb.entries && Object.prototype.hasOwnProperty.call(prevDb.entries, entry.relPath)
        ? prevDb.entries[entry.relPath]
        : null;

    if (entry.isDir) {
      if (prevEntry && prevEntry.isDir) {
        if (entry.status === 'leftOrphan') {
          recordAction(
            entry.relPath,
            true,
            'deleteLeft',
            0,
            '右侧已删除目录 → 双向同步清理左侧空目录 / Deleted on right -> remove left empty folder',
          );
        } else if (entry.status === 'rightOrphan') {
          recordAction(
            entry.relPath,
            true,
            'deleteRight',
            0,
            '左侧已删除目录 → 双向同步清理右侧空目录 / Deleted on left -> remove right empty folder',
          );
        }
      }
      continue;
    }

    const lSize = entry.left?.size ?? 0;
    const rSize = entry.right?.size ?? 0;

    const effectiveStatus: FolderDiffStatus =
      entry.status === 'renamed'
        ? entry.left
          ? 'leftOrphan'
          : 'rightOrphan'
        : entry.status;

    if (effectiveStatus === 'same' || effectiveStatus === 'error') continue;

    if (!prevDb) {
      if (effectiveStatus === 'leftOrphan' || effectiveStatus === 'leftNewer') {
        recordAction(entry.relPath, false, 'copyLeftToRight', lSize, '双向同步 → 左侧较新复制到右侧');
      } else if (effectiveStatus === 'rightOrphan' || effectiveStatus === 'rightNewer') {
        recordAction(entry.relPath, false, 'copyRightToLeft', rSize, '双向同步 → 右侧较新复制到左侧');
      } else {
        recordAction(
          entry.relPath,
          false,
          'conflict',
          Math.max(lSize, rSize),
          '时间戳相近但内容不同（冲突）',
        );
      }
      continue;
    }

    if (effectiveStatus === 'leftOrphan') {
      if (prevEntry && entry.left) {
        if (syncEntryMatchesMetaWeb(prevEntry, entry.left)) {
          recordAction(
            entry.relPath,
            false,
            'deleteLeft',
            lSize,
            '右侧已删除且左侧未变更 → 同步删除左侧 / Deleted on right (left unchanged) -> delete left',
          );
        } else {
          recordAction(
            entry.relPath,
            false,
            'conflict',
            lSize,
            '删除与修改冲突（右侧已删除，左侧已修改）/ Delete-vs-modify conflict (deleted on right, modified on left)',
          );
        }
      } else {
        recordAction(
          entry.relPath,
          false,
          'copyLeftToRight',
          lSize,
          '双向同步 → 左侧新增复制到右侧 / New on left -> copy to right',
        );
      }
    } else if (effectiveStatus === 'rightOrphan') {
      if (prevEntry && entry.right) {
        if (syncEntryMatchesMetaWeb(prevEntry, entry.right)) {
          recordAction(
            entry.relPath,
            false,
            'deleteRight',
            rSize,
            '左侧已删除且右侧未变更 → 同步删除右侧 / Deleted on left (right unchanged) -> delete right',
          );
        } else {
          recordAction(
            entry.relPath,
            false,
            'conflict',
            rSize,
            '删除与修改冲突（左侧已删除，右侧已修改）/ Delete-vs-modify conflict (deleted on left, modified on right)',
          );
        }
      } else {
        recordAction(
          entry.relPath,
          false,
          'copyRightToLeft',
          rSize,
          '双向同步 → 右侧新增复制到左侧 / New on right -> copy to left',
        );
      }
    } else if (
      effectiveStatus === 'leftNewer' ||
      effectiveStatus === 'rightNewer' ||
      effectiveStatus === 'diff'
    ) {
      if (prevEntry && entry.left && entry.right) {
        const lSame = syncEntryMatchesMetaWeb(prevEntry, entry.left);
        const rSame = syncEntryMatchesMetaWeb(prevEntry, entry.right);
        if (!lSame && rSame) {
          recordAction(
            entry.relPath,
            false,
            'copyLeftToRight',
            lSize,
            '双向同步 → 仅左侧已修改，更新右侧 / Modified on left only -> copy to right',
          );
        } else if (lSame && !rSame) {
          recordAction(
            entry.relPath,
            false,
            'copyRightToLeft',
            rSize,
            '双向同步 → 仅右侧已修改，更新左侧 / Modified on right only -> copy to left',
          );
        } else if (!lSame && !rSame) {
          recordAction(
            entry.relPath,
            false,
            'conflict',
            Math.max(lSize, rSize),
            '双向修改冲突（上次同步后两侧均有变更）/ Dual-modify conflict (both sides modified since last sync)',
          );
        } else if (effectiveStatus === 'leftNewer') {
          recordAction(entry.relPath, false, 'copyLeftToRight', lSize, '双向同步 → 左侧较新复制到右侧');
        } else if (effectiveStatus === 'rightNewer') {
          recordAction(entry.relPath, false, 'copyRightToLeft', rSize, '双向同步 → 右侧较新复制到左侧');
        } else {
          recordAction(
            entry.relPath,
            false,
            'conflict',
            Math.max(lSize, rSize),
            '时间戳相近但内容不同（冲突）',
          );
        }
      } else if (effectiveStatus === 'leftNewer') {
        recordAction(entry.relPath, false, 'copyLeftToRight', lSize, '双向同步 → 左侧较新复制到右侧');
      } else if (effectiveStatus === 'rightNewer') {
        recordAction(entry.relPath, false, 'copyRightToLeft', rSize, '双向同步 → 右侧较新复制到左侧');
      } else {
        recordAction(
          entry.relPath,
          false,
          'conflict',
          Math.max(lSize, rSize),
          '时间戳相近但内容不同（冲突）',
        );
      }
    }
  }

  return {
    preset: 'twoWayUpdate',
    leftRoot: compare.leftRoot,
    rightRoot: compare.rightRoot,
    items,
    copyToRightCount,
    copyToLeftCount,
    deleteLeftCount,
    deleteRightCount,
    conflictCount,
    totalTransferBytes,
    ...(isTruncated ? { truncated: true } : {}),
  };
}

// ============================================================================
// Checksum Manifest Generator & Verifier (SHA-256, MD5, CRC32)
// ============================================================================

export type ChecksumManifestAlgorithmWeb = 'sha256' | 'md5' | 'crc32';

export interface ChecksumInputEntryWeb {
  relPath: string;
  bytes: Uint8Array | string;
}

export interface ChecksumManifestEntryWeb {
  relPath: string;
  hash: string;
  size: number;
}

export interface ChecksumManifestResultWeb {
  root: string;
  algorithm: ChecksumManifestAlgorithmWeb;
  fileCount: number;
  totalBytes: number;
  truncated: boolean;
  manifestText: string;
  entries: ChecksumManifestEntryWeb[];
}

export interface ChecksumVerifyItemWeb {
  relPath: string;
  expected: string;
  actual?: string | null;
  status: 'ok' | 'mismatch' | 'missing' | 'error';
  message?: string | null;
}

export interface ChecksumVerifyReportWeb {
  root: string;
  total: number;
  okCount: number;
  mismatchCount: number;
  missingCount: number;
  errorCount: number;
  items: ChecksumVerifyItemWeb[];
}

const DEFAULT_MANIFEST_MAX_FILES_WEB = 50_000;
const HARD_MANIFEST_MAX_FILES_WEB = 500_000;
const MAX_VERIFY_MANIFEST_LINES_WEB = 500_000;

function parseChecksumAlgorithmWeb(raw: string): ChecksumManifestAlgorithmWeb {
  const norm = String(raw ?? '')
    .trim()
    .replace(/[-_]/g, '')
    .toLowerCase();
  if (norm === 'sha256') return 'sha256';
  if (norm === 'md5') return 'md5';
  if (norm === 'crc32') return 'crc32';
  throw new Error(
    `不支持的校验算法（支持 sha256、md5、crc32）/ Unsupported checksum algorithm (supported: sha256, md5, crc32): ${raw}`,
  );
}

function detectChecksumAlgorithmFromHexWeb(hex: string): ChecksumManifestAlgorithmWeb | null {
  if (!/^[0-9a-fA-F]+$/.test(hex)) return null;
  if (hex.length === 64) return 'sha256';
  if (hex.length === 32) return 'md5';
  if (hex.length === 8) return 'crc32';
  return null;
}

function computeChecksumSyncWeb(bytes: Uint8Array, algo: ChecksumManifestAlgorithmWeb): string {
  if (algo === 'sha256') {
    const h = new StreamingSha256();
    h.update(bytes);
    return h.digestHex();
  }
  if (algo === 'md5') {
    return computeMd5HexWeb(bytes);
  }
  return (computeCrc32Web(bytes) >>> 0).toString(16).padStart(8, '0');
}

function toBytesWeb(data: Uint8Array | string): Uint8Array {
  return typeof data === 'string' ? encUtf8(data) : data;
}

function normalizeChecksumEntriesInput(
  input:
    | Iterable<ChecksumInputEntryWeb>
    | Map<string, Uint8Array | string>
    | Record<string, Uint8Array | string>,
): Array<{ relPath: string; bytes: Uint8Array }> {
  const out: Array<{ relPath: string; bytes: Uint8Array }> = [];
  if (input instanceof Map) {
    for (const [k, v] of input.entries()) {
      out.push({ relPath: k, bytes: toBytesWeb(v) });
    }
  } else if (Symbol.iterator in Object(input)) {
    for (const item of input as Iterable<ChecksumInputEntryWeb>) {
      if (item && typeof item.relPath === 'string') {
        out.push({ relPath: item.relPath, bytes: toBytesWeb(item.bytes) });
      }
    }
  } else if (input && typeof input === 'object') {
    for (const [k, v] of Object.entries(input as Record<string, Uint8Array | string>)) {
      out.push({ relPath: k, bytes: toBytesWeb(v) });
    }
  }
  return out;
}

function validateSafeManifestRelPathWeb(raw: string): string | null {
  if (!raw || raw.includes('\0')) return null;
  if (raw.startsWith('/') || raw.startsWith('\\')) return null;
  if (/^[A-Za-z]:/.test(raw)) return null;
  const norm = raw.replace(/\\/g, '/');
  const segs = norm.split('/');
  const clean: string[] = [];
  for (const seg of segs) {
    if (!seg || seg === '.') continue;
    if (seg === '..') return null;
    clean.push(seg);
  }
  return clean.length > 0 ? clean.join('/') : null;
}

function stripSafeDotSlashWeb(raw: string): string {
  let cur = raw;
  while (cur.startsWith('./') || cur.startsWith('.\\')) {
    cur = cur.slice(2);
  }
  return cur;
}

/**
 * Generates a standard `<HEX>  <rel/path>` checksum manifest for in-memory file entries
 * using `'sha256'`, `'md5'`, or `'crc32'`.
 */
export function generateChecksumManifestWeb(
  entries:
    | Iterable<ChecksumInputEntryWeb>
    | Map<string, Uint8Array | string>
    | Record<string, Uint8Array | string>,
  algorithm: ChecksumManifestAlgorithmWeb | string = 'sha256',
  options?: { root?: string; maxFiles?: number },
): ChecksumManifestResultWeb {
  const algo = parseChecksumAlgorithmWeb(algorithm);
  const rawMax = Math.floor(Number(options?.maxFiles) || 0);
  const limit =
    rawMax <= 0
      ? DEFAULT_MANIFEST_MAX_FILES_WEB
      : Math.min(rawMax, HARD_MANIFEST_MAX_FILES_WEB);

  const normalized = normalizeChecksumEntriesInput(entries)
    .map((e) => ({
      relPath: validateSafeManifestRelPathWeb(stripSafeDotSlashWeb(e.relPath)),
      bytes: e.bytes,
    }))
    .filter((e): e is { relPath: string; bytes: Uint8Array } => e.relPath !== null)
    .sort((a, b) => (a.relPath < b.relPath ? -1 : a.relPath > b.relPath ? 1 : 0));

  const truncated = normalized.length > limit;
  const selected = truncated ? normalized.slice(0, limit) : normalized;

  const manifestEntries: ChecksumManifestEntryWeb[] = [];
  let totalBytes = 0;
  let manifestText = '';

  for (const item of selected) {
    const hash = computeChecksumSyncWeb(item.bytes, algo);
    const size = item.bytes.byteLength;
    totalBytes += size;
    manifestEntries.push({ relPath: item.relPath, hash, size });
    manifestText += `${hash}  ${item.relPath}\n`;
  }

  return {
    root: options?.root ?? '',
    algorithm: algo,
    fileCount: manifestEntries.length,
    totalBytes,
    truncated,
    manifestText,
    entries: manifestEntries,
  };
}

type ParsedManifestLineWeb =
  | {
      kind: 'entry';
      expected: string;
      rawRel: string;
      declaredAlgo: ChecksumManifestAlgorithmWeb | null;
    }
  | { kind: 'malformed'; raw: string };

function parseManifestLineWeb(line: string): ParsedManifestLineWeb | null {
  const trimmedEnd = line.replace(/[\r\n]+$/, '');
  const trimmed = trimmedEnd.trimStart();
  if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith(';')) return null;

  // BSD-style: `SHA256 (rel/path) = <HEX>` / `MD5 (...) = ...` / `CRC32 (...) = ...`
  const bsdEq = trimmed.indexOf(') = ');
  if (bsdEq > 0) {
    const prefix = trimmed.slice(0, bsdEq);
    const rhs = trimmed.slice(bsdEq + 4).trim().toLowerCase();
    const openParen = prefix.indexOf(' (');
    if (openParen > 0 && rhs) {
      const algRaw = prefix.slice(0, openParen);
      const pathRaw = prefix.slice(openParen + 2);
      try {
        const alg = parseChecksumAlgorithmWeb(algRaw);
        if (pathRaw) {
          return { kind: 'entry', expected: rhs, rawRel: pathRaw, declaredAlgo: alg };
        }
      } catch {
        // fall through to standard parser
      }
    }
  }

  // Standard format: `<HEX>  <path>`, `<HEX> *<path>`, `<HEX>\t<path>`, `<HEX> <path>`
  let splitPos = -1;
  for (let i = 0; i < trimmed.length; i++) {
    const c = trimmed[i];
    if (c === ' ' || c === '\t') {
      splitPos = i;
      break;
    }
  }
  if (splitPos < 0) return { kind: 'malformed', raw: trimmed };

  const hashPart = trimmed.slice(0, splitPos);
  const rest = trimmed.slice(splitPos);
  let pathAfterSep: string;
  if (rest.startsWith('  ')) pathAfterSep = rest.slice(2);
  else if (rest.startsWith(' *')) pathAfterSep = rest.slice(2);
  else if (rest.startsWith('\t')) pathAfterSep = rest.slice(1);
  else pathAfterSep = rest.replace(/^[ \t]+/, '');

  const pathPart = pathAfterSep.startsWith('*') ? pathAfterSep.slice(1) : pathAfterSep;
  if (!hashPart || !pathPart) return { kind: 'malformed', raw: trimmed };
  return {
    kind: 'entry',
    expected: hashPart.toLowerCase(),
    rawRel: pathPart,
    declaredAlgo: null,
  };
}

/**
 * Verifies every entry in `manifestText` against an in-memory set of files.
 * Auto-detects SHA-256 (64 hex), MD5 (32 hex), and CRC32 (8 hex) digests per line and
 * strictly rejects path-traversal / absolute / NUL escape paths as `'error'`.
 */
export function verifyChecksumManifestWeb(
  entries:
    | Iterable<ChecksumInputEntryWeb>
    | Map<string, Uint8Array | string>
    | Record<string, Uint8Array | string>,
  manifestText: string,
  options?: { root?: string },
): ChecksumVerifyReportWeb {
  const fileMap = new Map<string, Uint8Array>();
  for (const item of normalizeChecksumEntriesInput(entries)) {
    const safeRel = validateSafeManifestRelPathWeb(stripSafeDotSlashWeb(item.relPath));
    if (safeRel) fileMap.set(safeRel, item.bytes);
  }

  const lines = String(manifestText ?? '').split('\n');
  const parsed: ParsedManifestLineWeb[] = [];
  for (const line of lines) {
    const p = parseManifestLineWeb(line);
    if (!p) continue;
    if (parsed.length >= MAX_VERIFY_MANIFEST_LINES_WEB) {
      throw new Error(
        `校验清单行数超出安全上限 (${MAX_VERIFY_MANIFEST_LINES_WEB}) / Checksum manifest exceeds safety line limit`,
      );
    }
    parsed.push(p);
  }

  const items: ChecksumVerifyItemWeb[] = [];
  let okCount = 0;
  let mismatchCount = 0;
  let missingCount = 0;
  let errorCount = 0;

  for (const entry of parsed) {
    if (entry.kind === 'malformed') {
      errorCount++;
      items.push({
        relPath: entry.raw,
        expected: '',
        actual: null,
        status: 'error',
        message: '无法解析校验行格式 / Malformed checksum line',
      });
      continue;
    }

    const detected = detectChecksumAlgorithmFromHexWeb(entry.expected);
    const algo =
      entry.declaredAlgo !== null
        ? detected === entry.declaredAlgo
          ? entry.declaredAlgo
          : null
        : detected;
    if (!algo) {
      errorCount++;
      items.push({
        relPath: entry.rawRel,
        expected: entry.expected,
        actual: null,
        status: 'error',
        message: '无法识别的摘要长度或非十六进制格式 / Unrecognized or invalid hex digest',
      });
      continue;
    }

    const safeRel = validateSafeManifestRelPathWeb(stripSafeDotSlashWeb(entry.rawRel));
    if (!safeRel) {
      errorCount++;
      items.push({
        relPath: entry.rawRel,
        expected: entry.expected,
        actual: null,
        status: 'error',
        message: '拒绝越界或非法相对路径 / Refusing unsafe or escaping relative path',
      });
      continue;
    }

    const bytes = fileMap.get(safeRel);
    if (!bytes) {
      missingCount++;
      items.push({
        relPath: entry.rawRel,
        expected: entry.expected,
        actual: null,
        status: 'missing',
        message: null,
      });
      continue;
    }

    const actual = computeChecksumSyncWeb(bytes, algo);
    const matched = actual.toLowerCase() === entry.expected.toLowerCase();
    if (matched) okCount++;
    else mismatchCount++;
    items.push({
      relPath: entry.rawRel,
      expected: entry.expected,
      actual,
      status: matched ? 'ok' : 'mismatch',
      message: null,
    });
  }

  return {
    root: options?.root ?? '',
    total: items.length,
    okCount,
    mismatchCount,
    missingCount,
    errorCount,
    items,
  };
}

// ============================================================================
// .gitignore Matcher, Sync Conflict Copy Naming & Folder Markdown/JSON Summary
// (v1.13.0)
// ============================================================================

const MAX_GITIGNORE_BYTES_WEB = 2 * 1024 * 1024;
const DEFAULT_FOLDER_MD_MAX_ROWS_WEB = 500;

export type SyncConflictPolicyWeb = 'skip' | 'keepNewer' | 'keepLarger' | 'renameBoth';

type GitIgnoreTokenWeb =
  | { kind: 'lit'; ch: string }
  | { kind: 'qmark' }
  | { kind: 'star' }
  | { kind: 'globstar' }
  | { kind: 'globstarSlash' }
  | { kind: 'slashGlobstar' }
  | { kind: 'charClass'; negated: boolean; ranges: Array<[number, number]> };

export interface GitIgnoreRuleWeb {
  rawPattern: string;
  negated: boolean;
  dirOnly: boolean;
  anchored: boolean;
  tokens: GitIgnoreTokenWeb[];
}

export interface GitIgnoreMatcherWeb {
  scopes: Map<string, GitIgnoreRuleWeb[]>;
}

function stripUnescapedTrailingSpacesWeb(line: string): string {
  let s = line.replace(/\r$/, '');
  while (s.endsWith(' ')) {
    const prefix = s.slice(0, -1);
    let bsCount = 0;
    for (let i = prefix.length - 1; i >= 0 && prefix[i] === '\\'; i--) bsCount++;
    if (bsCount % 2 === 0) s = prefix;
    else break;
  }
  return s;
}

function tokenizeGitIgnoreGlobWeb(pattern: string): GitIgnoreTokenWeb[] {
  const tokens: GitIgnoreTokenWeb[] = [];
  const n = pattern.length;
  let i = 0;

  while (i < n) {
    const ch = pattern[i];
    if (ch === '\\') {
      if (i + 1 < n) {
        tokens.push({ kind: 'lit', ch: pattern[i + 1] });
        i += 2;
      } else {
        i++;
      }
      continue;
    }
    if (ch === '[') {
      let j = i + 1;
      let negated = false;
      if (j < n && (pattern[j] === '!' || pattern[j] === '^')) {
        negated = true;
        j++;
      }
      const ranges: Array<[number, number]> = [];
      let closed = false;
      let first = true;
      while (j < n) {
        if (pattern[j] === ']' && !first) {
          closed = true;
          j++;
          break;
        }
        first = false;
        let c1 = pattern.charCodeAt(j);
        if (pattern[j] === '\\' && j + 1 < n) {
          j++;
          c1 = pattern.charCodeAt(j);
        }
        if (j + 2 < n && pattern[j + 1] === '-' && pattern[j + 2] !== ']') {
          j += 2;
          let c2 = pattern.charCodeAt(j);
          if (pattern[j] === '\\' && j + 1 < n) {
            j++;
            c2 = pattern.charCodeAt(j);
          }
          ranges.push(c1 <= c2 ? [c1, c2] : [c2, c1]);
        } else {
          ranges.push([c1, c1]);
        }
        j++;
      }
      if (closed) {
        tokens.push({ kind: 'charClass', negated, ranges });
        i = j;
        continue;
      }
      tokens.push({ kind: 'lit', ch: '[' });
      i++;
      continue;
    }
    // Handle `/**` at segment boundary (matches zero or more trailing segments)
    if (
      ch === '/' &&
      i + 2 < n &&
      pattern[i + 1] === '*' &&
      pattern[i + 2] === '*' &&
      (i + 3 === n || pattern[i + 3] === '/')
    ) {
      if (i + 3 === n) {
        tokens.push({ kind: 'slashGlobstar' });
        i += 3;
      } else {
        // `/**/` matches `/` OR `/anything/`
        tokens.push({ kind: 'lit', ch: '/' });
        tokens.push({ kind: 'globstarSlash' });
        i += 4;
      }
      continue;
    }
    if (ch === '*' && i + 1 < n && pattern[i + 1] === '*') {
      let end = i + 2;
      while (end < n && pattern[end] === '*') end++;
      if (end < n && pattern[end] === '/') {
        tokens.push({ kind: 'globstarSlash' });
        i = end + 1;
      } else {
        tokens.push({ kind: 'globstar' });
        i = end;
      }
      continue;
    }
    if (ch === '*') {
      if (tokens.length === 0 || tokens[tokens.length - 1].kind !== 'star') {
        tokens.push({ kind: 'star' });
      }
      i++;
      continue;
    }
    if (ch === '?') {
      tokens.push({ kind: 'qmark' });
      i++;
      continue;
    }
    tokens.push({ kind: 'lit', ch });
    i++;
  }

  return tokens;
}

function charClassMatchesCode(
  tok: { negated: boolean; ranges: Array<[number, number]> },
  code: number,
): boolean {
  if (code === 47 /* '/' */) return false;
  let hit = false;
  for (let i = 0; i < tok.ranges.length; i++) {
    const [lo, hi] = tok.ranges[i];
    if (code >= lo && code <= hi) {
      hit = true;
      break;
    }
  }
  return tok.negated ? !hit : hit;
}

/**
 * Guaranteed linear/polynomial DP glob matcher for `.gitignore` tokens (zero regex backtracking).
 */
function matchGitIgnoreTokensWeb(tokens: GitIgnoreTokenWeb[], text: string): boolean {
  const tLen = tokens.length;
  const n = text.length;
  let prev = new Uint8Array(n + 1);
  let curr = new Uint8Array(n + 1);
  prev[0] = 1;

  for (let ti = 0; ti < tLen; ti++) {
    const tok = tokens[ti];
    curr.fill(0);

    if (tok.kind === 'globstar') {
      let seen = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) seen = 1;
        curr[j] = seen;
      }
    } else if (tok.kind === 'globstarSlash') {
      // Matches empty string OR any prefix ending at `/`
      let seen = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) {
          curr[j] = 1;
          seen = 1;
        }
        if (seen && j > 0 && text.charCodeAt(j - 1) === 47) {
          curr[j] = 1;
        }
      }
    } else if (tok.kind === 'slashGlobstar') {
      // Matches empty OR `/` followed by anything
      let activeAfterSlash = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) curr[j] = 1;
        if (activeAfterSlash) curr[j] = 1;
        if (prev[j] && j < n && text.charCodeAt(j) === 47) {
          activeAfterSlash = 1;
        }
      }
    } else if (tok.kind === 'star') {
      let active = 0;
      for (let j = 0; j <= n; j++) {
        if (prev[j]) active = 1;
        curr[j] = active;
        if (j < n && text.charCodeAt(j) === 47) active = 0;
      }
    } else if (tok.kind === 'qmark') {
      for (let j = 0; j < n; j++) {
        if (prev[j] && text.charCodeAt(j) !== 47) curr[j + 1] = 1;
      }
    } else if (tok.kind === 'charClass') {
      for (let j = 0; j < n; j++) {
        if (prev[j] && charClassMatchesCode(tok, text.charCodeAt(j))) curr[j + 1] = 1;
      }
    } else {
      const want = tok.ch.charCodeAt(0);
      for (let j = 0; j < n; j++) {
        if (prev[j] && text.charCodeAt(j) === want) curr[j + 1] = 1;
      }
    }

    const tmp = prev;
    prev = curr;
    curr = tmp;
  }

  return prev[n] === 1;
}

function parseGitIgnoreRulesFromStrWeb(content: string): GitIgnoreRuleWeb[] {
  const rules: GitIgnoreRuleWeb[] = [];
  for (const rawLine of content.split('\n')) {
    const line = stripUnescapedTrailingSpacesWeb(rawLine);
    if (!line || line.startsWith('#')) continue;

    let negated = false;
    let pat = line;
    if (pat.startsWith('!')) {
      negated = true;
      pat = pat.slice(1);
    }
    if (!pat) continue;

    let dirOnly = false;
    if (pat.endsWith('/')) {
      dirOnly = true;
      pat = pat.replace(/\/+$/, '');
      if (!pat) continue;
    }

    const anchored = pat.includes('/');
    if (pat.startsWith('/')) {
      pat = pat.slice(1);
      if (!pat) continue;
    }

    rules.push({
      rawPattern: pat,
      negated,
      dirOnly,
      anchored,
      tokens: tokenizeGitIgnoreGlobWeb(pat),
    });
  }
  return rules;
}

function normalizeGitIgnoreRelWeb(raw: string): string {
  let s = raw.replace(/\\/g, '/');
  while (s.startsWith('./')) s = s.slice(2);
  return s.replace(/^\/+|\/+$/g, '');
}

/**
 * Adds scoped `.gitignore` rules to an existing `GitIgnoreMatcherWeb` (e.g. `baseRel = ""`
 * for root `.gitignore` or `"packages/app"` for a nested `.gitignore`).
 */
export function addGitIgnoreRulesWeb(
  matcher: GitIgnoreMatcherWeb,
  baseRel: string,
  gitignoreText: string,
): GitIgnoreMatcherWeb {
  const key = normalizeGitIgnoreRelWeb(baseRel.trim());
  const parsed = parseGitIgnoreRulesFromStrWeb(gitignoreText.replace(/^\uFEFF/, ''));
  if (parsed.length > 0) {
    const existing = matcher.scopes.get(key);
    if (existing) existing.push(...parsed);
    else matcher.scopes.set(key, parsed);
  }
  return matcher;
}

/**
 * Creates a `.gitignore` matcher initialized from `gitignoreText` (scoped to `baseRel`, default root `""`).
 */
export function createGitIgnoreMatcherWeb(
  gitignoreText: string,
  baseRel = '',
): GitIgnoreMatcherWeb {
  const matcher: GitIgnoreMatcherWeb = { scopes: new Map() };
  return addGitIgnoreRulesWeb(matcher, baseRel, gitignoreText);
}

function evaluateGitIgnoreScopeWeb(
  rules: GitIgnoreRuleWeb[],
  subRel: string,
  isDir: boolean,
): boolean | null {
  const slashIdx = subRel.lastIndexOf('/');
  const basename = slashIdx >= 0 ? subRel.slice(slashIdx + 1) : subRel;
  let decision: boolean | null = null;
  for (let i = 0; i < rules.length; i++) {
    const rule = rules[i];
    if (rule.dirOnly && !isDir) continue;
    const candidate = rule.anchored ? subRel : basename;
    if (matchGitIgnoreTokensWeb(rule.tokens, candidate)) {
      decision = !rule.negated;
    }
  }
  return decision;
}

function isIgnoredDirectGitIgnoreWeb(
  matcher: GitIgnoreMatcherWeb,
  normRel: string,
  isDir: boolean,
): boolean {
  if (matcher.scopes.size === 0 || !normRel) return false;
  let ignored = false;

  const rootRules = matcher.scopes.get('');
  if (rootRules) {
    const dec = evaluateGitIgnoreScopeWeb(rootRules, normRel, isDir);
    if (dec !== null) ignored = dec;
  }

  let slashIdx = normRel.indexOf('/');
  while (slashIdx >= 0) {
    const scopeKey = normRel.slice(0, slashIdx);
    const subRel = normRel.slice(slashIdx + 1);
    if (subRel) {
      const scopeRules = matcher.scopes.get(scopeKey);
      if (scopeRules) {
        const dec = evaluateGitIgnoreScopeWeb(scopeRules, subRel, isDir);
        if (dec !== null) ignored = dec;
      }
    }
    slashIdx = normRel.indexOf('/', slashIdx + 1);
  }
  return ignored;
}

/**
 * Returns `true` if `relPath` is ignored under `matcher`, including when any ancestor directory
 * of `relPath` is ignored.
 */
export function isPathIgnoredByGitIgnoreWeb(
  matcher: GitIgnoreMatcherWeb,
  relPath: string,
  isDir = false,
): boolean {
  if (!matcher || matcher.scopes.size === 0) return false;
  const norm = normalizeGitIgnoreRelWeb(relPath);
  if (!norm) return false;

  let slashIdx = norm.indexOf('/');
  while (slashIdx >= 0) {
    const ancestor = norm.slice(0, slashIdx);
    if (isIgnoredDirectGitIgnoreWeb(matcher, ancestor, true)) return true;
    slashIdx = norm.indexOf('/', slashIdx + 1);
  }
  return isIgnoredDirectGitIgnoreWeb(matcher, norm, isDir);
}

/**
 * Builds a deterministic zero-loss conflict copy relative path for `renameBoth` sync conflicts,
 * matching desktop naming (`<stem> (conflict-left)<ext>`, `<stem> (conflict-right)<ext>`,
 * and `-2`/`-3` suffix fallback when `attempt > 1`).
 */
export function buildConflictCopyNameWeb(
  relPath: string,
  side: 'left' | 'right',
  attempt = 1,
): string {
  const norm = normalizeGitIgnoreRelWeb(relPath);
  const slashIdx = norm.lastIndexOf('/');
  const parent = slashIdx >= 0 ? norm.slice(0, slashIdx) : '';
  const fileName = slashIdx >= 0 ? norm.slice(slashIdx + 1) : norm;
  const dotIdx = fileName.lastIndexOf('.');
  const hasExt = dotIdx > 0 && dotIdx < fileName.length - 1;
  const stem = hasExt ? fileName.slice(0, dotIdx) : fileName;
  const extPart = hasExt ? fileName.slice(dotIdx) : '';
  const tag = side === 'left' ? 'conflict-left' : 'conflict-right';
  const n = Math.max(1, Math.floor(Number(attempt) || 1));
  const suffix = n === 1 ? `(${tag})` : `(${tag}-${n})`;
  const nextName = `${stem} ${suffix}${extPart}`;
  return parent ? `${parent}/${nextName}` : nextName;
}

// --- Folder Diff Markdown & JSON Summary Exporters ---

export interface FolderDiffSummaryCountsWeb {
  totalItems: number;
  sameFiles: number;
  diffFiles: number;
  contentDiffFiles: number;
  leftNewerFiles: number;
  rightNewerFiles: number;
  leftOrphanFiles: number;
  rightOrphanFiles: number;
  renamedFiles: number;
  changedFiles: number;
  totalLeftBytes: number;
  totalRightBytes: number;
  elapsedMs: number;
}

export interface FolderDiffJsonEntryWeb {
  relPath: string;
  name: string;
  isDir: boolean;
  isArchive: boolean;
  status: FolderDiffStatus;
  contentDiff: boolean;
  leftSize?: number;
  rightSize?: number;
  leftModifiedMs?: number;
  rightModifiedMs?: number;
  pairedRelPath?: string;
  detail?: string;
}

export interface FolderDiffJsonSummaryWeb {
  leftRoot: string;
  rightRoot: string;
  leftIsArchive: boolean;
  rightIsArchive: boolean;
  counts: FolderDiffSummaryCountsWeb;
  changedEntries: FolderDiffJsonEntryWeb[];
}

function escapeMarkdownCellWeb(raw: string): string {
  return String(raw ?? '')
    .replace(/\|/g, '\\|')
    .replace(/\r\n/g, ' ')
    .replace(/[\r\n]/g, ' ');
}

function statusMarkdownLabelWeb(status: FolderDiffStatus): string {
  switch (status) {
    case 'same':
      return 'Same';
    case 'diff':
      return 'Diff';
    case 'leftNewer':
      return 'Left Newer';
    case 'rightNewer':
      return 'Right Newer';
    case 'leftOrphan':
      return 'Left Only';
    case 'rightOrphan':
      return 'Right Only';
    case 'renamed':
      return 'Renamed';
    case 'error':
      return 'Error';
    default:
      return String(status);
  }
}

/**
 * Exports a folder comparison result as GFM Markdown containing roots, aggregate summary counts,
 * and a pipe/newline-escaped status table capped at `maxRows` (`0` or omitted defaults to `500`).
 */
export function exportFolderDiffMarkdownWeb(
  compare: FolderCompareResult,
  maxRows = 0,
): string {
  const cap = maxRows > 0 ? Math.floor(maxRows) : DEFAULT_FOLDER_MD_MAX_ROWS_WEB;
  const s = compare.stats;
  const renamedFiles = s.renamedFiles ?? 0;
  const changedFiles =
    s.diffFiles +
    s.leftNewerFiles +
    s.rightNewerFiles +
    s.leftOrphanFiles +
    s.rightOrphanFiles +
    renamedFiles;

  const lines: string[] = [
    '# Folder Diff Summary',
    '',
    `- **Left**: \`${escapeMarkdownCellWeb(compare.leftRoot)}\``,
    `- **Right**: \`${escapeMarkdownCellWeb(compare.rightRoot)}\``,
    `- **Totals**: ${s.totalItems} items (${s.sameFiles} same, ${changedFiles} changed: ${s.diffFiles} diff, ${s.leftNewerFiles} left newer, ${s.rightNewerFiles} right newer, ${s.leftOrphanFiles} left only, ${s.rightOrphanFiles} right only, ${renamedFiles} renamed)`,
    `- **Bytes**: left ${s.totalLeftBytes} B / right ${s.totalRightBytes} B`,
    '',
  ];

  if (compare.entries.length === 0) {
    lines.push('_No entries._', '');
    return lines.join('\n');
  }

  lines.push('| Path | Type | Status | Left Size | Right Size | Detail |');
  lines.push('| --- | --- | --- | ---: | ---: | --- |');

  const shown = Math.min(compare.entries.length, cap);
  for (let i = 0; i < shown; i++) {
    const entry = compare.entries[i];
    const entryType = entry.isDir ? 'dir' : entry.isArchive ? 'archive' : 'file';
    const leftSize = entry.left && !entry.left.isDir ? `${entry.left.size} B` : '-';
    const rightSize = entry.right && !entry.right.isDir ? `${entry.right.size} B` : '-';
    const detailRaw = entry.detail ?? entry.pairedRelPath ?? '';
    lines.push(
      `| ${escapeMarkdownCellWeb(entry.relPath)} | ${entryType} | ${statusMarkdownLabelWeb(entry.status)} | ${leftSize} | ${rightSize} | ${escapeMarkdownCellWeb(detailRaw)} |`,
    );
  }

  if (compare.entries.length > cap) {
    const omitted = compare.entries.length - cap;
    lines.push(
      '',
      `_Showing ${shown} of ${compare.entries.length} entries (${omitted} omitted; cap: ${cap})._`,
    );
  }

  lines.push('');
  return lines.join('\n');
}

/**
 * Exports a pretty-printed structured JSON summary of a folder comparison containing root
 * metadata, aggregate counts, and changed entries (excluding identical files, manually ignored
 * entries, and matched container directories).
 */
export function exportFolderDiffJsonSummaryWeb(compare: FolderCompareResult): string {
  const s = compare.stats;
  const renamedFiles = s.renamedFiles ?? 0;
  const contentDiffFiles = s.contentDiffFiles ?? 0;
  const changedFiles =
    s.diffFiles +
    s.leftNewerFiles +
    s.rightNewerFiles +
    s.leftOrphanFiles +
    s.rightOrphanFiles +
    renamedFiles;

  const changedEntries: FolderDiffJsonEntryWeb[] = [];
  for (const rawEntry of compare.entries) {
    const e = rawEntry as FolderEntryNodeWeb;
    if (e.manuallyIgnored || e.status === 'same') continue;
    const isMatchedDir = Boolean(e.isDir && e.left?.isDir && e.right?.isDir);
    if (isMatchedDir) continue;

    const item: FolderDiffJsonEntryWeb = {
      relPath: e.relPath,
      name: e.name,
      isDir: e.isDir,
      isArchive: e.isArchive,
      status: e.status,
      contentDiff: Boolean(e.contentDiff),
    };
    if (e.left && !e.left.isDir) {
      item.leftSize = e.left.size;
      item.leftModifiedMs = e.left.modifiedMs;
    }
    if (e.right && !e.right.isDir) {
      item.rightSize = e.right.size;
      item.rightModifiedMs = e.right.modifiedMs;
    }
    if (e.pairedRelPath) item.pairedRelPath = e.pairedRelPath;
    if (e.detail) item.detail = e.detail;
    changedEntries.push(item);
  }

  const summary: FolderDiffJsonSummaryWeb = {
    leftRoot: compare.leftRoot,
    rightRoot: compare.rightRoot,
    leftIsArchive: compare.leftIsArchive,
    rightIsArchive: compare.rightIsArchive,
    counts: {
      totalItems: s.totalItems,
      sameFiles: s.sameFiles,
      diffFiles: s.diffFiles,
      contentDiffFiles,
      leftNewerFiles: s.leftNewerFiles,
      rightNewerFiles: s.rightNewerFiles,
      leftOrphanFiles: s.leftOrphanFiles,
      rightOrphanFiles: s.rightOrphanFiles,
      renamedFiles,
      changedFiles,
      totalLeftBytes: s.totalLeftBytes,
      totalRightBytes: s.totalRightBytes,
      elapsedMs: s.elapsedMs,
    },
    changedEntries,
  };

  return JSON.stringify(summary, null, 2);
}




