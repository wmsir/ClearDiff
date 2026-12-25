import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from '../api/ipc';

export type PatchLineKind = 'context' | 'add' | 'remove';

export interface PatchLine {
  kind: PatchLineKind;
  text: string;
  noNewline: boolean;
}

export interface PatchHunk {
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  section: string;
  lines: PatchLine[];
}

export interface FilePatch {
  oldPath: string;
  newPath: string;
  isNewFile: boolean;
  isDeletedFile: boolean;
  header: string[];
  hunks: PatchHunk[];
}

export interface UnifiedPatch {
  files: FilePatch[];
}

export interface PatchApplyOptions {
  fuzz: number;
  maxOffset?: number | null;
  ignoreWhitespace: boolean;
  reverse: boolean;
}

export type PatchRejectReason = 'contextMismatch' | 'alreadyApplied' | 'outOfRange';

export interface AppliedHunk {
  index: number;
  oldStart: number;
  appliedAt: number;
  offset: number;
  fuzz: number;
  outputStart: number;
  outputCount: number;
}

export interface RejectedHunk {
  index: number;
  oldStart: number;
  reason: PatchRejectReason;
  message: string;
  hunkText: string;
}

export interface PatchApplyResult {
  output: string;
  appliedHunks: AppliedHunk[];
  rejectedHunks: RejectedHunk[];
  totalHunks: number;
  maxOffset: number;
  maxFuzz: number;
  clean: boolean;
  endsWithNewline: boolean;
}

function stripCr(line: string): string {
  return line.endsWith('\r') ? line.slice(0, -1) : line;
}

function unquotePatchPath(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    const inner = trimmed.slice(1, -1);
    let out = '';
    for (let i = 0; i < inner.length; i++) {
      const ch = inner[i];
      if (ch === '\\' && i + 1 < inner.length) {
        const next = inner[++i];
        if (next === 't') out += '\t';
        else if (next === 'n') out += '\n';
        else if (next === 'r') out += '\r';
        else if (next === '"') out += '"';
        else if (next === '\\') out += '\\';
        else out += '\\' + next;
      } else {
        out += ch;
      }
    }
    return out;
  }
  return trimmed;
}

function parseHeaderPath(rest: string, expectedPrefix: string): [string, boolean] {
  const beforeTab = rest.split('\t')[0]?.trim() ?? '';
  const unquoted = unquotePatchPath(beforeTab);
  if (unquoted === '/dev/null' || unquoted === 'dev/null') {
    return ['/dev/null', true];
  }
  const cleaned = unquoted.startsWith(expectedPrefix)
    ? unquoted.slice(expectedPrefix.length)
    : unquoted;
  return [cleaned, false];
}

function parseRangePair(token: string, prefix: '-' | '+', lineNo: number): [number, number] {
  if (!token.startsWith(prefix)) {
    throw new Error(`Patch parse error at line ${lineNo}: invalid range '${token}'`);
  }
  const body = token.slice(1);
  const comma = body.indexOf(',');
  if (comma >= 0) {
    const start = Number.parseInt(body.slice(0, comma), 10);
    const count = Number.parseInt(body.slice(comma + 1), 10);
    if (!Number.isFinite(start) || !Number.isFinite(count) || start < 0 || count < 0) {
      throw new Error(`Patch parse error at line ${lineNo}: invalid range '${token}'`);
    }
    return [start, count];
  }
  const start = Number.parseInt(body, 10);
  if (!Number.isFinite(start) || start < 0) {
    throw new Error(`Patch parse error at line ${lineNo}: invalid line number '${body}'`);
  }
  return [start, 1];
}

function parseHunkHeader(line: string, lineNo: number): PatchHunk {
  const afterOpen = line.slice(3);
  const endMarker = afterOpen.indexOf(' @@');
  if (endMarker < 0) {
    throw new Error(`Patch parse error at line ${lineNo}: missing closing '@@'`);
  }
  const ranges = afterOpen.slice(0, endMarker).trim();
  const section = afterOpen.slice(endMarker + 3).trim();
  const parts = ranges.split(/\s+/);
  if (parts.length < 2) {
    throw new Error(`Patch parse error at line ${lineNo}: incomplete hunk header`);
  }
  const [oldStart, oldCount] = parseRangePair(parts[0], '-', lineNo);
  const [newStart, newCount] = parseRangePair(parts[1], '+', lineNo);
  return { oldStart, oldCount, newStart, newCount, section, lines: [] };
}

function parseDiffGitPaths(line: string): [string, string] {
  const rest = line.slice('diff --git '.length).trim();
  const splitPos = rest.indexOf(' b/');
  if (splitPos >= 0) {
    const [oldP] = parseHeaderPath(rest.slice(0, splitPos).trim(), 'a/');
    const [newP] = parseHeaderPath(rest.slice(splitPos + 1).trim(), 'b/');
    return [oldP, newP];
  }
  const parts = rest.split(/\s+/);
  const [oldP] = parseHeaderPath(parts[0] ?? '', 'a/');
  const [newP] = parseHeaderPath(parts[1] ?? '', 'b/');
  return [oldP, newP];
}

function isGitMetadataLine(line: string): boolean {
  return (
    line.startsWith('index ') ||
    line.startsWith('old mode ') ||
    line.startsWith('new mode ') ||
    line.startsWith('new file mode ') ||
    line.startsWith('deleted file mode ') ||
    line.startsWith('similarity index ') ||
    line.startsWith('dissimilarity index ') ||
    line.startsWith('rename from ') ||
    line.startsWith('rename to ') ||
    line.startsWith('copy from ') ||
    line.startsWith('copy to ') ||
    line.startsWith('Binary files ') ||
    line === 'GIT binary patch'
  );
}

/** Pure TypeScript mirror of `cleardiff_diff::parse_unified_patch` (Web / HarmonyOS fallback). */
export function parseUnifiedPatch(patchText: string): UnifiedPatch {
  const rawLines = patchText.split('\n').map(stripCr);
  const files: FilePatch[] = [];
  let current: FilePatch | null = null;
  let pendingHeader: string[] = [];
  let i = 0;

  while (i < rawLines.length) {
    const line = rawLines[i];

    if (line.startsWith('diff --git ')) {
      if (current) files.push(current);
      const [oldPath, newPath] = parseDiffGitPaths(line);
      current = {
        oldPath,
        newPath,
        isNewFile: false,
        isDeletedFile: false,
        header: [...pendingHeader, line],
        hunks: [],
      };
      pendingHeader = [];
      i++;
      continue;
    }

    if (line.startsWith('--- ') && i + 1 < rawLines.length && rawLines[i + 1].startsWith('+++ ')) {
      const [oldPath, isNewFile] = parseHeaderPath(line.slice(4), 'a/');
      const [newPath, isDeletedFile] = parseHeaderPath(rawLines[i + 1].slice(4), 'b/');
      const attach =
        current !== null &&
        current.hunks.length === 0 &&
        current.header.some((h) => h.startsWith('diff --git '));
      if (attach && current) {
        current.oldPath = oldPath;
        current.newPath = newPath;
        current.isNewFile = current.isNewFile || isNewFile;
        current.isDeletedFile = current.isDeletedFile || isDeletedFile;
      } else {
        if (current) files.push(current);
        current = {
          oldPath,
          newPath,
          isNewFile,
          isDeletedFile,
          header: pendingHeader,
          hunks: [],
        };
        pendingHeader = [];
      }
      i += 2;
      continue;
    }

    if (line.startsWith('@@ ')) {
      const hunk = parseHunkHeader(line, i + 1);
      let remOld = hunk.oldCount;
      let remNew = hunk.newCount;
      i++;

      while (i < rawLines.length && (remOld > 0 || remNew > 0)) {
        const hl = rawLines[i];
        if (hl.startsWith('\\ ')) {
          if (hunk.lines.length > 0) hunk.lines[hunk.lines.length - 1].noNewline = true;
          i++;
          continue;
        }
        if (hl.startsWith(' ')) {
          if (remOld === 0 || remNew === 0) {
            throw new Error(`Patch parse error at line ${i + 1}: unexpected context line`);
          }
          hunk.lines.push({ kind: 'context', text: hl.slice(1), noNewline: false });
          remOld--;
          remNew--;
          i++;
        } else if (hl.startsWith('-')) {
          if (remOld === 0) {
            throw new Error(`Patch parse error at line ${i + 1}: unexpected removed line`);
          }
          hunk.lines.push({ kind: 'remove', text: hl.slice(1), noNewline: false });
          remOld--;
          i++;
        } else if (hl.startsWith('+')) {
          if (remNew === 0) {
            throw new Error(`Patch parse error at line ${i + 1}: unexpected added line`);
          }
          hunk.lines.push({ kind: 'add', text: hl.slice(1), noNewline: false });
          remNew--;
          i++;
        } else if (hl === '' && remOld > 0 && remNew > 0) {
          hunk.lines.push({ kind: 'context', text: '', noNewline: false });
          remOld--;
          remNew--;
          i++;
        } else {
          throw new Error(`Patch parse error at line ${i + 1}: unexpected line '${hl}'`);
        }
      }

      if (i < rawLines.length && rawLines[i].startsWith('\\ ')) {
        if (hunk.lines.length > 0) hunk.lines[hunk.lines.length - 1].noNewline = true;
        i++;
      }

      if (remOld !== 0 || remNew !== 0) {
        throw new Error(
          `Patch parse error at line ${Math.min(i, rawLines.length)}: truncated hunk`,
        );
      }

      if (!current) {
        current = {
          oldPath: '',
          newPath: '',
          isNewFile: hunk.oldStart === 0 && hunk.oldCount === 0,
          isDeletedFile: hunk.newStart === 0 && hunk.newCount === 0,
          header: pendingHeader,
          hunks: [],
        };
        pendingHeader = [];
      }
      current.hunks.push(hunk);
      continue;
    }

    if (current && current.hunks.length === 0 && isGitMetadataLine(line)) {
      if (line.startsWith('new file mode')) current.isNewFile = true;
      else if (line.startsWith('deleted file mode')) current.isDeletedFile = true;
      current.header.push(line);
      i++;
      continue;
    }

    if (!current && (line.startsWith('Index: ') || line.startsWith('===='))) {
      pendingHeader.push(line);
    }

    i++;
  }

  if (current) files.push(current);
  if (files.length === 0) {
    throw new Error('No valid unified diff headers or hunks found in patch');
  }
  return { files };
}

function collapseWs(line: string): string {
  return line.replace(/\s+/g, ' ').trim();
}

function sliceMatchesNormalized(haystack: string[], start: number, needle: string[]): boolean {
  if (start + needle.length > haystack.length) return false;
  for (let k = 0; k < needle.length; k++) {
    if (haystack[start + k] !== needle[k]) return false;
  }
  return true;
}

function searchMatchPos(
  workLines: string[],
  pattern: string[],
  expectedIdx: number,
  minAllowed: number,
  maxOffset: number | null | undefined,
): number | null {
  if (pattern.length === 0) {
    return Math.max(minAllowed, Math.min(workLines.length, expectedIdx));
  }
  if (pattern.length > workLines.length) return null;
  const maxStart = workLines.length - pattern.length;
  if (minAllowed > maxStart) return null;

  const limit = maxOffset ?? Math.max(Math.abs(expectedIdx - minAllowed), Math.abs(maxStart - expectedIdx));
  // Clamp starting distance directly into the valid [minAllowed, maxStart] range to avoid wasted iterations.
  let startDist = 0;
  if (expectedIdx < minAllowed) {
    startDist = minAllowed - expectedIdx;
  } else if (expectedIdx > maxStart) {
    startDist = expectedIdx - maxStart;
  }
  if (startDist > limit) return null;

  for (let dist = startDist; dist <= limit; dist++) {
    if (dist === 0) {
      if (expectedIdx >= minAllowed && expectedIdx <= maxStart && sliceMatchesNormalized(workLines, expectedIdx, pattern)) {
        return expectedIdx;
      }
      continue;
    }
    const up = expectedIdx + dist;
    const down = expectedIdx - dist;
    if (up > maxStart && down < minAllowed) break;
    if (up >= minAllowed && up <= maxStart && sliceMatchesNormalized(workLines, up, pattern)) {
      return up;
    }
    if (down >= minAllowed && down <= maxStart && sliceMatchesNormalized(workLines, down, pattern)) {
      return down;
    }
  }
  return null;
}

function formatHunkText(hunk: PatchHunk): string {
  let out = `@@ -${hunk.oldStart},${hunk.oldCount} +${hunk.newStart},${hunk.newCount} @@`;
  if (hunk.section) out += ` ${hunk.section}`;
  out += '\n';
  for (const l of hunk.lines) {
    const prefix = l.kind === 'context' ? ' ' : l.kind === 'add' ? '+' : '-';
    out += `${prefix}${l.text}\n`;
    if (l.noNewline) out += '\\ No newline at end of file\n';
  }
  return out;
}

function orientHunk(hunk: PatchHunk, reverse: boolean): PatchHunk {
  if (!reverse) return hunk;
  return {
    oldStart: hunk.newStart,
    oldCount: hunk.newCount,
    newStart: hunk.oldStart,
    newCount: hunk.oldCount,
    section: hunk.section,
    lines: hunk.lines.map((l) => ({
      kind: l.kind === 'context' ? 'context' : l.kind === 'add' ? 'remove' : 'add',
      text: l.text,
      noNewline: l.noNewline,
    })),
  };
}

function splitOriginal(original: string): { lines: string[]; eol: string; endsWithNewline: boolean } {
  const eol = original.includes('\r\n') ? '\r\n' : '\n';
  if (original.length === 0) return { lines: [], eol, endsWithNewline: false };
  const endsWithNewline = original.endsWith('\n');
  let body = original;
  if (endsWithNewline) {
    body = body.slice(0, -1);
    if (body.endsWith('\r')) body = body.slice(0, -1);
  }
  return { lines: body.split('\n').map(stripCr), eol, endsWithNewline };
}

/** Pure TypeScript mirror of `cleardiff_diff::apply_unified_patch_with` (O(N+H) streaming output builder). */
export function applyUnifiedPatch(
  original: string,
  filePatch: FilePatch,
  partialOpts?: Partial<PatchApplyOptions>,
): PatchApplyResult {
  const opts: PatchApplyOptions = {
    fuzz: partialOpts?.fuzz ?? 2,
    maxOffset: partialOpts?.maxOffset ?? null,
    ignoreWhitespace: partialOpts?.ignoreWhitespace ?? false,
    reverse: partialOpts?.reverse ?? false,
  };

  const { lines: origLines, eol, endsWithNewline: initialEol } = splitOriginal(original);
  const origNorm = opts.ignoreWhitespace ? origLines.map(collapseWs) : origLines;
  let endsWithNewline = initialEol;
  const outLines: string[] = [];
  const appliedHunks: AppliedHunk[] = [];
  const rejectedHunks: RejectedHunk[] = [];
  let srcCursor = 0; // next unread index in origLines (monotonic)
  let maxOffset = 0;
  let maxFuzz = 0;
  const totalHunks = filePatch.hunks.length;

  for (let hunkIdx = 0; hunkIdx < filePatch.hunks.length; hunkIdx++) {
    const hunk = orientHunk(filePatch.hunks[hunkIdx], opts.reverse);
    let leadCtx = 0;
    while (leadCtx < hunk.lines.length && hunk.lines[leadCtx].kind === 'context') leadCtx++;
    let trailCtx = 0;
    while (
      trailCtx < hunk.lines.length &&
      hunk.lines[hunk.lines.length - 1 - trailCtx].kind === 'context'
    ) {
      trailCtx++;
    }
    const hasEdits = hunk.lines.some((l) => l.kind !== 'context');
    const maxSafeFuzz = hasEdits ? Math.min(opts.fuzz, Math.max(leadCtx, trailCtx)) : 0;

    // Expected index in original source coordinates (running delta is already accounted for by outLines vs srcCursor).
    const origExpected = hunk.oldCount === 0 ? hunk.oldStart : Math.max(0, hunk.oldStart - 1);

    let match: {
      srcPos: number;
      fuzz: number;
      trimLead: number;
      oldLen: number;
      newPat: string[];
    } | null = null;

    for (let fuzz = 0; fuzz <= maxSafeFuzz; fuzz++) {
      const trimLead = Math.min(fuzz, leadCtx);
      const trimTrail = Math.min(fuzz, trailCtx);
      if (hasEdits && trimLead + trimTrail >= hunk.lines.length) continue;
      const slice = hunk.lines.slice(trimLead, hunk.lines.length - trimTrail);
      const oldPat = slice.filter((l) => l.kind !== 'add').map((l) => l.text);
      const oldPatNorm = opts.ignoreWhitespace ? oldPat.map(collapseWs) : oldPat;
      const newPat = slice.filter((l) => l.kind !== 'remove').map((l) => l.text);

      if (oldPat.length === 0) {
        if (fuzz > 0) continue;
        if (origExpected >= srcCursor && origExpected <= origLines.length) {
          match = { srcPos: origExpected, fuzz, trimLead, oldLen: 0, newPat };
          break;
        }
        continue;
      }

      const pos = searchMatchPos(
        origNorm,
        oldPatNorm,
        origExpected + trimLead,
        srcCursor,
        opts.maxOffset,
      );
      if (pos !== null) {
        match = { srcPos: pos, fuzz, trimLead, oldLen: oldPat.length, newPat };
        break;
      }
    }

    if (match) {
      // Stream untouched lines from srcCursor..match.srcPos into outLines in O(1) amortized
      for (let k = srcCursor; k < match.srcPos; k++) {
        outLines.push(origLines[k]);
      }
      const outStart = outLines.length;
      for (let k = 0; k < match.newPat.length; k++) {
        outLines.push(match.newPat[k]);
      }
      const touchedEof = match.srcPos + match.oldLen === origLines.length;
      srcCursor = match.srcPos + match.oldLen;

      if (touchedEof) {
        if (outLines.length === 0) {
          endsWithNewline = false;
        } else {
          const lastNew = [...hunk.lines].reverse().find((l) => l.kind !== 'remove');
          const lastOld = [...hunk.lines].reverse().find((l) => l.kind !== 'add');
          if (lastNew) {
            if (lastNew.noNewline) endsWithNewline = false;
            else if (lastNew.kind === 'add' || lastOld?.noNewline) endsWithNewline = true;
          }
        }
      }

      const logicalSrcStart = match.srcPos - match.trimLead;
      const offset = logicalSrcStart - origExpected;
      if (Math.abs(offset) > Math.abs(maxOffset)) maxOffset = offset;
      if (match.fuzz > maxFuzz) maxFuzz = match.fuzz;
      const logicalOutStart = outStart - match.trimLead;

      appliedHunks.push({
        index: hunkIdx,
        oldStart: hunk.oldStart,
        appliedAt: Math.max(0, logicalOutStart) + 1,
        offset,
        fuzz: match.fuzz,
        outputStart: outStart + 1,
        outputCount: match.newPat.length,
      });
    } else {
      const fullNew = hunk.lines.filter((l) => l.kind !== 'remove').map((l) => l.text);
      const fullNewNorm = opts.ignoreWhitespace ? fullNew.map(collapseWs) : fullNew;
      const alreadyApplied =
        fullNew.length > 0 &&
        searchMatchPos(origNorm, fullNewNorm, origExpected, 0, opts.maxOffset) !== null;

      let reason: PatchRejectReason;
      let message: string;
      if (alreadyApplied) {
        reason = 'alreadyApplied';
        message = `Hunk #${hunkIdx + 1} (line ${hunk.oldStart}) appears to be already applied`;
      } else if (origExpected > origLines.length || (hunk.oldCount > origLines.length && origLines.length > 0)) {
        reason = 'outOfRange';
        message = `Hunk #${hunkIdx + 1} expects line ${hunk.oldStart} (${hunk.oldCount} lines) beyond target length (${origLines.length} lines)`;
      } else {
        reason = 'contextMismatch';
        message = `Hunk #${hunkIdx + 1} failed at line ${hunk.oldStart} (context mismatch even with fuzz ${opts.fuzz})`;
      }

      rejectedHunks.push({
        index: hunkIdx,
        oldStart: hunk.oldStart,
        reason,
        message,
        hunkText: formatHunkText(hunk),
      });
    }
  }

  for (let k = srcCursor; k < origLines.length; k++) {
    outLines.push(origLines[k]);
  }
  if (outLines.length === 0) {
    endsWithNewline = false;
  }

  const output =
    outLines.length === 0 ? '' : outLines.join(eol) + (endsWithNewline ? eol : '');

  return {
    output,
    appliedHunks,
    rejectedHunks,
    totalHunks,
    maxOffset,
    maxFuzz,
    clean: rejectedHunks.length === 0,
    endsWithNewline,
  };
}

/** Pure TypeScript mirror of `cleardiff_diff::apply_patch_text` (Web / HarmonyOS fallback). */
export function applyPatchText(
  original: string,
  patchText: string,
  fileIndex = 0,
  options?: Partial<PatchApplyOptions>,
): PatchApplyResult {
  const parsed = parseUnifiedPatch(patchText);
  const fp = parsed.files[fileIndex];
  if (!fp) {
    throw new Error(
      `Patch file index ${fileIndex} out of bounds (patch has ${parsed.files.length} file(s))`,
    );
  }
  return applyUnifiedPatch(original, fp, options);
}

/**
 * IPC wrapper used by PatchApplyView until/alongside `ipc.ts` wiring:
 * calls Rust `parse_unified_patch_cmd` in Tauri runtime and transparently falls back to
 * client-side TS parser in Web/HarmonyOS mode or if command isn't registered yet.
 */
export async function invokeParseUnifiedPatch(patchText: string): Promise<UnifiedPatch> {
  if (isTauriRuntime()) {
    try {
      return await invoke<UnifiedPatch>('parse_unified_patch_cmd', { patchText });
    } catch (err) {
      const msg = String(err);
      if (!msg.includes('not found') && !msg.includes('unknown command')) {
        throw err;
      }
    }
  }
  return parseUnifiedPatch(patchText);
}

export async function invokeApplyPatchText(
  original: string,
  patchText: string,
  fileIndex = 0,
  options?: Partial<PatchApplyOptions>,
): Promise<PatchApplyResult> {
  const fullOpts: PatchApplyOptions = {
    fuzz: options?.fuzz ?? 2,
    maxOffset: options?.maxOffset ?? null,
    ignoreWhitespace: options?.ignoreWhitespace ?? false,
    reverse: options?.reverse ?? false,
  };
  if (isTauriRuntime()) {
    try {
      return await invoke<PatchApplyResult>('apply_unified_patch_cmd', {
        original,
        patchText,
        fileIndex,
        options: fullOpts,
      });
    } catch (err) {
      const msg = String(err);
      if (!msg.includes('not found') && !msg.includes('unknown command')) {
        throw err;
      }
    }
  }
  return applyPatchText(original, patchText, fileIndex, fullOpts);
}
