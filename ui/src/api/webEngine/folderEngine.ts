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
} from './bridgeDemo';
import {
  compareFilesChunkedWeb,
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
  writeRawBytesWeb,
} from './encodingBinary';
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

  const tolMs = (opts.timestampToleranceSecs ?? 2) * 1000;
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
        item.sameContent = l.size === r.size && Math.abs(l.modifiedMs - r.modifiedMs) <= tolMs;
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
        item.sameContent = l.size === r.size && Math.abs(l.modifiedMs - r.modifiedMs) <= tolMs;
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
          l.size === r.size && Math.abs(l.modifiedMs - r.modifiedMs) <= tolMs;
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
        if (item.unreadable) {
          status = 'diff';
          detail = trWeb('无法读取，未能比较内容', 'Unreadable — content not compared');
          contentDiff = false;
        } else if (sameContent) {
          status = 'same';
          detail = item.detail ?? null;
        } else if (l.modifiedMs - r.modifiedMs > tolMs) {
          status = 'leftNewer';
          detail =
            item.detail ??
            (opts.criteria === 'timestampSize'
              ? l.size !== r.size
                ? trWeb('大小不同 · 左侧较新', 'Size differs · left newer')
                : trWeb('左侧较新', 'Left newer')
              : trWeb('二进制内容不同', 'Binary content differs'));
          contentDiff = opts.criteria === 'timestampSize' ? l.size !== r.size : true;
        } else if (r.modifiedMs - l.modifiedMs > tolMs) {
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
  optionsOrPermanent?: boolean | { useTrash?: boolean; permanentDelete?: boolean },
): Promise<SyncExecutionReport> {
  const report: SyncExecutionReport = { copiedFiles: 0, deletedItems: 0, skippedItems: 0, bytesTransferred: 0, errors: [] };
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

  for (const item of items) {
    if (!item.enabled || item.action === 'skip' || item.action === 'conflict') {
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
        if (harmony && isNativeFsPath(lp) && isNativeFsPath(rp)) {
          const ok = await harmony.copyFile(lp, rp);
          if (!ok) throw new Error('复制失败 / Copy failed');
        } else {
          const b = await readFolderEntryBytesWeb(lp);
          await writeRawBytesWeb(rp, b, false);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'copyRightToLeft') {
        if (harmony && isNativeFsPath(rp) && isNativeFsPath(lp)) {
          const ok = await harmony.copyFile(rp, lp);
          if (!ok) throw new Error('复制失败 / Copy failed');
        } else {
          const b = await readFolderEntryBytesWeb(rp);
          await writeRawBytesWeb(lp, b, false);
        }
        report.copiedFiles++;
        report.bytesTransferred += item.size;
      } else if (item.action === 'deleteLeft') {
        await deletePathWithTrashWeb(lp, useTrash);
        report.deletedItems++;
      } else if (item.action === 'deleteRight') {
        await deletePathWithTrashWeb(rp, useTrash);
        report.deletedItems++;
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


