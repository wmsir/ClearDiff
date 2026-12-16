import type {
  AlignedDiffRow,
  DiffHunkSummary,
  TextDiffOptions,
  TextDiffResult,
  TextDiffStats,
} from '../api/types';

export interface ManualAlignAnchor {
  /** 1-based line number on the Left side */
  leftLine: number;
  /** 1-based line number on the Right side */
  rightLine: number;
}

/**
 * Inserts or updates a manual alignment anchor while keeping all anchors strictly
 * monotonic (non-crossing): any existing anchor that crosses the new pair is dropped.
 */
export function upsertManualAlignAnchor(
  existing: readonly ManualAlignAnchor[],
  leftLine: number,
  rightLine: number,
): ManualAlignAnchor[] {
  if (leftLine < 1 || rightLine < 1) return [...existing];
  const filtered = existing.filter((a) => {
    if (a.leftLine === leftLine || a.rightLine === rightLine) return false;
    const bothBefore = a.leftLine < leftLine && a.rightLine < rightLine;
    const bothAfter = a.leftLine > leftLine && a.rightLine > rightLine;
    return bothBefore || bothAfter;
  });
  filtered.push({ leftLine, rightLine });
  filtered.sort((a, b) => a.leftLine - b.leftLine);
  return filtered;
}

/**
 * Computes a segmented diff honoring user-defined manual alignment anchors `(leftLine, rightLine)`.
 * Each anchored pair is guaranteed to occupy the same aligned row (computing inline char/word spans),
 * while the regions before, between, and after anchors are diffed independently by `diffFn`.
 */
export async function computeAnchoredDiff(
  leftText: string,
  rightText: string,
  anchors: readonly ManualAlignAnchor[],
  opts: TextDiffOptions,
  diffFn: (l: string, r: string, o: TextDiffOptions) => Promise<TextDiffResult> | TextDiffResult,
): Promise<TextDiffResult> {
  if (!anchors.length) {
    return diffFn(leftText, rightText, opts);
  }
  const leftLines = leftText === '' ? [] : leftText.split('\n');
  const rightLines = rightText === '' ? [] : rightText.split('\n');

  // Keep only strictly valid, monotonic anchors within bounds
  const valid: ManualAlignAnchor[] = [];
  let lastL = 0;
  let lastR = 0;
  for (const a of [...anchors].sort((x, y) => x.leftLine - y.leftLine)) {
    if (
      a.leftLine > lastL &&
      a.rightLine > lastR &&
      a.leftLine <= leftLines.length &&
      a.rightLine <= rightLines.length
    ) {
      valid.push({ leftLine: a.leftLine, rightLine: a.rightLine });
      lastL = a.leftLine;
      lastR = a.rightLine;
    }
  }
  if (!valid.length) {
    return diffFn(leftText, rightText, opts);
  }

  interface SegmentSpec {
    lStart: number; // 0-based inclusive
    lEnd: number;   // 0-based exclusive
    rStart: number;
    rEnd: number;
    forcedPair: boolean;
  }

  const segments: SegmentSpec[] = [];
  let curL = 0;
  let curR = 0;
  for (const a of valid) {
    const lIdx = a.leftLine - 1;
    const rIdx = a.rightLine - 1;
    if (lIdx > curL || rIdx > curR) {
      segments.push({ lStart: curL, lEnd: lIdx, rStart: curR, rEnd: rIdx, forcedPair: false });
    }
    segments.push({ lStart: lIdx, lEnd: lIdx + 1, rStart: rIdx, rEnd: rIdx + 1, forcedPair: true });
    curL = lIdx + 1;
    curR = rIdx + 1;
  }
  if (curL < leftLines.length || curR < rightLines.length) {
    segments.push({
      lStart: curL,
      lEnd: leftLines.length,
      rStart: curR,
      rEnd: rightLines.length,
      forcedPair: false,
    });
  }

  const rows: AlignedDiffRow[] = [];
  const hunks: DiffHunkSummary[] = [];
  const stats: TextDiffStats = {
    totalRows: 0,
    sameLines: 0,
    unimportantLines: 0,
    changedLines: 0,
    leftOnlyLines: 0,
    rightOnlyLines: 0,
    totalHunks: 0,
  };
  let approximate = false;

  for (const seg of segments) {
    const segLeft = seg.lEnd > seg.lStart ? leftLines.slice(seg.lStart, seg.lEnd).join('\n') : '';
    const segRight = seg.rEnd > seg.rStart ? rightLines.slice(seg.rStart, seg.rEnd).join('\n') : '';
    const sub = await diffFn(segLeft, segRight, opts);
    if (sub.approximate) approximate = true;

    const baseRowOffset = rows.length;
    const baseHunkOffset = hunks.length;

    for (const r of sub.rows) {
      rows.push({
        ...r,
        rowIndex: baseRowOffset + r.rowIndex,
        hunkId: r.hunkId != null ? baseHunkOffset + r.hunkId : null,
        leftLineNo: r.leftLineNo != null ? seg.lStart + r.leftLineNo : null,
        rightLineNo: r.rightLineNo != null ? seg.rStart + r.rightLineNo : null,
      });
    }
    for (const h of sub.hunks) {
      hunks.push({
        ...h,
        id: baseHunkOffset + h.id,
        startRow: baseRowOffset + h.startRow,
        endRow: baseRowOffset + h.endRow,
        leftStartLine: seg.lStart + h.leftStartLine,
        rightStartLine: seg.rStart + h.rightStartLine,
      });
    }
    stats.sameLines += sub.stats.sameLines;
    stats.unimportantLines += sub.stats.unimportantLines;
    stats.changedLines += sub.stats.changedLines;
    stats.leftOnlyLines += sub.stats.leftOnlyLines;
    stats.rightOnlyLines += sub.stats.rightOnlyLines;
  }

  stats.totalRows = rows.length;
  stats.totalHunks = hunks.length;
  return { rows, hunks, stats, approximate };
}
