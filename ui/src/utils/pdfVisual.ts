/**
 * Pure-TypeScript visual PDF page comparison & Canvas pixel-diff helper.
 *
 * Works across Desktop, Browser, HarmonyOS, and Node unit tests with zero external dependencies:
 * - Pixel-level visual diff engine (diff highlight, red/cyan overlay, onion-skin blend, side-by-side)
 * - Coarse changed-region bounding box aggregation & changed-pixel percentage metrics
 * - Lightweight offline PDF page inspector & vector SVG preview fallback for pure Web / HarmonyOS
 */

import { extractPdfText, normalizeExtracted, sha256Hex } from './documentText';

export type PdfVisualBlendMode = 'diff' | 'overlay' | 'side-by-side' | 'onion';

export interface RgbaBuffer {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}

export interface PdfPixelDiffOptions {
  /** Per-channel delta threshold (0..255, default 18). */
  threshold?: number;
  /** Visual rendering mode (default 'diff'). */
  mode?: PdfVisualBlendMode;
  /** Blend opacity of right page when mode === 'onion' (0..1, default 0.5). */
  onionAlpha?: number;
}

export interface PdfDiffRegion {
  x: number;
  y: number;
  width: number;
  height: number;
  changedPixels: number;
}

export interface PdfPixelDiffResult {
  width: number;
  height: number;
  totalPixels: number;
  changedPixels: number;
  changedRatio: number;
  changedPercent: number;
  regions: PdfDiffRegion[];
  rgba: Uint8ClampedArray;
}

export interface PdfLitePageMeta {
  pageIndex: number;
  pageNumber: number;
  widthPt: number;
  heightPt: number;
}

export interface PdfLiteDocumentInfo {
  pageCount: number;
  isEncrypted: boolean;
  pages: PdfLitePageMeta[];
}

export interface PdfJsPagePreview {
  pageIndex: number;
  pageNumber: number;
  pageCount: number;
  widthPt: number;
  heightPt: number;
  widthPx: number;
  heightPx: number;
  hasTextLayer: boolean;
  textPreview: string;
  svgMarkup: string;
  dataUrl: string;
  contentSha256: string;
}

export interface PdfFallbackVisualDiff {
  pageIndex: number;
  leftPageCount: number;
  rightPageCount: number;
  left: PdfJsPagePreview | null;
  right: PdfJsPagePreview | null;
  dimensionsMatch: boolean;
  visualIdentical: boolean;
  textIdentical: boolean;
  summary: string;
}

const DEFAULT_THRESHOLD = 18;
const GRID_CELL_PX = 24;
const MAX_DIFF_DIMENSION = 4096;

/** Encodes a UTF-8 string into standard base64 in both Browser/WebView and Node runtimes. */
export function toBase64Utf8(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  if (typeof globalThis.btoa === 'function') {
    return globalThis.btoa(binary);
  }
  const maybeBuffer = (globalThis as unknown as { Buffer?: { from: (s: Uint8Array) => { toString: (enc: string) => string } } }).Buffer;
  if (maybeBuffer) {
    return maybeBuffer.from(bytes).toString('base64');
  }
  throw new Error('当前环境缺少 Base64 编码器 / Base64 encoder unavailable');
}

function samplePixelWhitePadded(
  buf: RgbaBuffer,
  x: number,
  y: number,
): [number, number, number, number] {
  if (x < 0 || y < 0 || x >= buf.width || y >= buf.height) {
    return [255, 255, 255, 255];
  }
  const off = (y * buf.width + x) * 4;
  return [
    buf.data[off] ?? 255,
    buf.data[off + 1] ?? 255,
    buf.data[off + 2] ?? 255,
    buf.data[off + 3] ?? 255,
  ];
}

function aggregateDiffRegions(
  gridCounts: Uint32Array,
  gridCols: number,
  gridRows: number,
  width: number,
  height: number,
): PdfDiffRegion[] {
  const visited = new Uint8Array(gridCols * gridRows);
  const regions: PdfDiffRegion[] = [];

  for (let gy = 0; gy < gridRows; gy++) {
    for (let gx = 0; gx < gridCols; gx++) {
      const startIdx = gy * gridCols + gx;
      if (visited[startIdx] || gridCounts[startIdx] === 0) continue;

      const stack: number[] = [startIdx];
      visited[startIdx] = 1;
      let minGx = gx;
      let maxGx = gx;
      let minGy = gy;
      let maxGy = gy;
      let changedPixels = 0;

      while (stack.length > 0) {
        const idx = stack.pop()!;
        const cy = Math.floor(idx / gridCols);
        const cx = idx - cy * gridCols;
        changedPixels += gridCounts[idx];
        if (cx < minGx) minGx = cx;
        if (cx > maxGx) maxGx = cx;
        if (cy < minGy) minGy = cy;
        if (cy > maxGy) maxGy = cy;

        const neighbors = [
          [cx - 1, cy],
          [cx + 1, cy],
          [cx, cy - 1],
          [cx, cy + 1],
        ];
        for (const [nx, ny] of neighbors) {
          if (nx < 0 || ny < 0 || nx >= gridCols || ny >= gridRows) continue;
          const nIdx = ny * gridCols + nx;
          if (!visited[nIdx] && gridCounts[nIdx] > 0) {
            visited[nIdx] = 1;
            stack.push(nIdx);
          }
        }
      }

      const x0 = minGx * GRID_CELL_PX;
      const y0 = minGy * GRID_CELL_PX;
      const x1 = Math.min(width, (maxGx + 1) * GRID_CELL_PX);
      const y1 = Math.min(height, (maxGy + 1) * GRID_CELL_PX);
      regions.push({
        x: x0,
        y: y0,
        width: Math.max(1, x1 - x0),
        height: Math.max(1, y1 - y0),
        changedPixels,
      });
    }
  }

  regions.sort((a, b) => (a.y !== b.y ? a.y - b.y : a.x - b.x));
  return regions;
}

/**
 * Computes pixel-level visual diff between two RGBA page buffers.
 * Supports `'diff'` (red/amber highlights), `'overlay'` (blue-vs-red visual proofread),
 * `'onion'` (alpha blend), and `'side-by-side'` (dual-pane annotated canvas).
 */
export function computeRgbaVisualDiff(
  left: RgbaBuffer,
  right: RgbaBuffer,
  options?: PdfPixelDiffOptions,
): PdfPixelDiffResult {
  const mode: PdfVisualBlendMode = options?.mode ?? 'diff';
  const threshold = Math.min(255, Math.max(0, Math.round(options?.threshold ?? DEFAULT_THRESHOLD)));
  const onionAlpha = Math.min(1, Math.max(0, options?.onionAlpha ?? 0.5));

  const cmpW = Math.min(MAX_DIFF_DIMENSION, Math.max(1, left.width, right.width));
  const cmpH = Math.min(MAX_DIFF_DIMENSION, Math.max(1, left.height, right.height));
  const totalPixels = cmpW * cmpH;

  const gridCols = Math.ceil(cmpW / GRID_CELL_PX);
  const gridRows = Math.ceil(cmpH / GRID_CELL_PX);
  const gridCounts = new Uint32Array(gridCols * gridRows);

  const isSideBySide = mode === 'side-by-side';
  const gapPx = isSideBySide ? 2 : 0;
  const outW = isSideBySide ? Math.min(MAX_DIFF_DIMENSION * 2 + gapPx, cmpW * 2 + gapPx) : cmpW;
  const outH = cmpH;
  const rgba = new Uint8ClampedArray(outW * outH * 4);
  const strongThreshold = Math.min(255, Math.max(threshold + 24, Math.round(threshold * 2.5)));

  let changedPixels = 0;

  for (let y = 0; y < cmpH; y++) {
    const gy = Math.floor(y / GRID_CELL_PX);
    for (let x = 0; x < cmpW; x++) {
      const [lr, lg, lb] = samplePixelWhitePadded(left, x, y);
      const [rr, rg, rb] = samplePixelWhitePadded(right, x, y);
      const dr = Math.abs(lr - rr);
      const dg = Math.abs(lg - rg);
      const db = Math.abs(lb - rb);
      const maxDelta = Math.max(dr, dg, db);
      const isDiff = maxDelta > threshold;

      if (isDiff) {
        changedPixels += 1;
        const gx = Math.floor(x / GRID_CELL_PX);
        gridCounts[gy * gridCols + gx] += 1;
      }

      if (isSideBySide) {
        const leftOff = (y * outW + x) * 4;
        const rightOff = (y * outW + (cmpW + gapPx + x)) * 4;
        if (isDiff) {
          // Subtle crimson tint on left, amber tint on right where pixels differ.
          rgba[leftOff] = Math.round(lr * 0.65 + 220 * 0.35);
          rgba[leftOff + 1] = Math.round(lg * 0.65 + 38 * 0.35);
          rgba[leftOff + 2] = Math.round(lb * 0.65 + 38 * 0.35);
          rgba[leftOff + 3] = 255;

          rgba[rightOff] = Math.round(rr * 0.65 + 245 * 0.35);
          rgba[rightOff + 1] = Math.round(rg * 0.65 + 158 * 0.35);
          rgba[rightOff + 2] = Math.round(rb * 0.65 + 11 * 0.35);
          rgba[rightOff + 3] = 255;
        } else {
          rgba[leftOff] = lr;
          rgba[leftOff + 1] = lg;
          rgba[leftOff + 2] = lb;
          rgba[leftOff + 3] = 255;

          rgba[rightOff] = rr;
          rgba[rightOff + 1] = rg;
          rgba[rightOff + 2] = rb;
          rgba[rightOff + 3] = 255;
        }
        continue;
      }

      const outOff = (y * outW + x) * 4;
      if (mode === 'onion') {
        const inv = 1 - onionAlpha;
        rgba[outOff] = Math.round(lr * inv + rr * onionAlpha);
        rgba[outOff + 1] = Math.round(lg * inv + rg * onionAlpha);
        rgba[outOff + 2] = Math.round(lb * inv + rb * onionAlpha);
        rgba[outOff + 3] = 255;
      } else if (mode === 'overlay') {
        if (!isDiff) {
          const lum = Math.round(lr * 0.299 + lg * 0.587 + lb * 0.114);
          const muted = Math.round(lum * 0.5 + 127.5);
          rgba[outOff] = muted;
          rgba[outOff + 1] = muted;
          rgba[outOff + 2] = muted;
          rgba[outOff + 3] = 255;
        } else {
          const leftLum = lr * 0.299 + lg * 0.587 + lb * 0.114;
          const rightLum = rr * 0.299 + rg * 0.587 + rb * 0.114;
          if (leftLum < rightLum) {
            // Present primarily on left (removed): cool blue highlight
            rgba[outOff] = 37;
            rgba[outOff + 1] = 99;
            rgba[outOff + 2] = 235;
            rgba[outOff + 3] = 255;
          } else {
            // Present primarily on right (added/changed): crimson highlight
            rgba[outOff] = 220;
            rgba[outOff + 1] = 38;
            rgba[outOff + 2] = 38;
            rgba[outOff + 3] = 255;
          }
        }
      } else {
        // Default 'diff' mode: strong structural changes in crimson red, subtle shifts in amber.
        if (!isDiff) {
          const lum = Math.round((lr + rr) * 0.15 + (lg + rg) * 0.295 + (lb + rb) * 0.055);
          const faded = Math.round(lum * 0.28 + 255 * 0.72);
          rgba[outOff] = faded;
          rgba[outOff + 1] = faded;
          rgba[outOff + 2] = faded;
          rgba[outOff + 3] = 255;
        } else if (maxDelta >= strongThreshold) {
          rgba[outOff] = 220;
          rgba[outOff + 1] = 38;
          rgba[outOff + 2] = 38;
          rgba[outOff + 3] = 255;
        } else {
          rgba[outOff] = 245;
          rgba[outOff + 1] = 158;
          rgba[outOff + 2] = 11;
          rgba[outOff + 3] = 255;
        }
      }
    }

    if (isSideBySide) {
      for (let g = 0; g < gapPx; g++) {
        const sepOff = (y * outW + cmpW + g) * 4;
        rgba[sepOff] = 148;
        rgba[sepOff + 1] = 163;
        rgba[sepOff + 2] = 184;
        rgba[sepOff + 3] = 255;
      }
    }
  }

  const changedRatio = totalPixels > 0 ? changedPixels / totalPixels : 0;
  const changedPercent = Math.round(changedRatio * 10000) / 100;
  const regions = aggregateDiffRegions(gridCounts, gridCols, gridRows, cmpW, cmpH);

  return {
    width: outW,
    height: outH,
    totalPixels,
    changedPixels,
    changedRatio,
    changedPercent,
    regions,
    rgba,
  };
}

/** Paints a computed `PdfPixelDiffResult` onto an HTML `<canvas>`. */
export function renderDiffToCanvas(canvas: HTMLCanvasElement, diff: PdfPixelDiffResult): void {
  canvas.width = diff.width;
  canvas.height = diff.height;
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    throw new Error('无法获取 Canvas 2D 上下文 / Unable to acquire Canvas 2D context');
  }
  const copy = new Uint8ClampedArray(diff.rgba.length);
  copy.set(diff.rgba);
  const imgData = new ImageData(copy, diff.width, diff.height);
  ctx.putImageData(imgData, 0, 0);
}

function loadImageDataUrl(dataUrl: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('无法解码页面图像数据 / Failed to decode page image data URL'));
    img.src = dataUrl;
  });
}

function rasterizeImageToRgba(img: HTMLImageElement, targetW?: number, targetH?: number): RgbaBuffer {
  const width = Math.min(
    MAX_DIFF_DIMENSION,
    Math.max(1, targetW ?? (img.naturalWidth || img.width || 1)),
  );
  const height = Math.min(
    MAX_DIFF_DIMENSION,
    Math.max(1, targetH ?? (img.naturalHeight || img.height || 1)),
  );
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    throw new Error('无法创建离屏画布 / Failed to create offscreen canvas context');
  }
  ctx.fillStyle = '#FFFFFF';
  ctx.fillRect(0, 0, width, height);
  ctx.drawImage(img, 0, 0, width, height);
  const imgData = ctx.getImageData(0, 0, width, height);
  return { width, height, data: imgData.data };
}

/**
 * Loads two rendered page data URLs (PNG or SVG), computes pixel-level visual diff on Canvas,
 * and returns metrics plus a PNG data URL of the visual diff overlay.
 */
export async function computeCanvasVisualDiff(
  leftDataUrl: string,
  rightDataUrl: string,
  options?: PdfPixelDiffOptions,
): Promise<PdfPixelDiffResult & { diffDataUrl: string }> {
  const [leftImg, rightImg] = await Promise.all([
    loadImageDataUrl(leftDataUrl),
    loadImageDataUrl(rightDataUrl),
  ]);
  const leftBuf = rasterizeImageToRgba(leftImg);
  const rightBuf = rasterizeImageToRgba(rightImg);
  const diff = computeRgbaVisualDiff(leftBuf, rightBuf, options);

  const outCanvas = document.createElement('canvas');
  renderDiffToCanvas(outCanvas, diff);
  const diffDataUrl = outCanvas.toDataURL('image/png');
  return { ...diff, diffDataUrl };
}

// ---------- Lightweight Pure-JS PDF Page Inspector & SVG Preview Fallback ----------

function xmlEscapeSvg(input: string): string {
  let out = '';
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    const code = input.charCodeAt(i);
    if (ch === '&') out += '&amp;';
    else if (ch === '<') out += '&lt;';
    else if (ch === '>') out += '&gt;';
    else if (ch === '"') out += '&quot;';
    else if (ch === "'") out += '&apos;';
    else if (code === 9 || code === 10 || code === 13) out += ' ';
    else if (code >= 0x20) out += ch;
  }
  return out;
}

/**
 * Inspects PDF page count and MediaBox dimensions purely in TypeScript for Web / HarmonyOS.
 */
export function inspectPdfPagesLite(bytes: Uint8Array): PdfLiteDocumentInfo {
  const head = new TextDecoder('latin1').decode(bytes.subarray(0, Math.min(bytes.length, 1024)));
  if (!head.includes('%PDF-')) {
    throw new Error('不是有效的 PDF 文件 / Not a valid PDF document');
  }
  const latin = new TextDecoder('latin1').decode(bytes);
  const isEncrypted = /\/Encrypt\s+(?:\d+\s+\d+\s+R|<<)/.test(latin);

  // Extract inherited /Pages MediaBox if defined
  let defaultWidth = 612;
  let defaultHeight = 792;
  const globalBox = /\/MediaBox\s*\[\s*(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s*\]/.exec(
    latin,
  );
  if (globalBox) {
    const w = Math.abs(Number(globalBox[3]) - Number(globalBox[1]));
    const h = Math.abs(Number(globalBox[4]) - Number(globalBox[2]));
    if (w > 1 && h > 1) {
      defaultWidth = w;
      defaultHeight = h;
    }
  }

  const pages: PdfLitePageMeta[] = [];
  const objRe = /(\d+)\s+\d+\s+obj\b([\s\S]*?)endobj/g;
  let match: RegExpExecArray | null;
  while ((match = objRe.exec(latin))) {
    const body = match[2];
    if (!/\/Type\s*\/Page(?![A-Za-z0-9_])/.test(body)) continue;
    let widthPt = defaultWidth;
    let heightPt = defaultHeight;
    const box = /\/MediaBox\s*\[\s*(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s+(-?\d+(?:\.\d+)?)\s*\]/.exec(
      body,
    );
    if (box) {
      const w = Math.abs(Number(box[3]) - Number(box[1]));
      const h = Math.abs(Number(box[4]) - Number(box[2]));
      if (w > 1 && h > 1) {
        widthPt = w;
        heightPt = h;
      }
    }
    const rotMatch = /\/Rotate\s+(-?\d+)/.exec(body);
    if (rotMatch) {
      const rot = (((Number(rotMatch[1]) % 360) + 360) % 360);
      if (rot === 90 || rot === 270) {
        const tmp = widthPt;
        widthPt = heightPt;
        heightPt = tmp;
      }
    }
    pages.push({
      pageIndex: pages.length,
      pageNumber: pages.length + 1,
      widthPt,
      heightPt,
    });
  }

  if (pages.length === 0) {
    // Check explicit /Count on a /Pages dictionary or fail if truncated/malformed without EOF/pages
    const hasEof = latin.includes('%%EOF');
    const hasTextOps = latin.includes('BT') && (latin.includes('Tj') || latin.includes('TJ'));
    if (!hasEof && !hasTextOps) {
      throw new Error('PDF 文件结构损坏或不完整 / Malformed or truncated PDF document');
    }
    pages.push({
      pageIndex: 0,
      pageNumber: 1,
      widthPt: defaultWidth,
      heightPt: defaultHeight,
    });
  }

  return {
    pageCount: pages.length,
    isEncrypted,
    pages,
  };
}

/**
 * Lightweight pure-JS SVG raster preview generator for a PDF page in pure Web / HarmonyOS builds.
 */
export async function renderPdfPageFallbackSvg(
  bytes: Uint8Array,
  pageIndex: number,
  dpi = 144,
): Promise<PdfJsPagePreview> {
  const info = inspectPdfPagesLite(bytes);
  if (info.isEncrypted) {
    throw new Error(
      '[CLEARDIFF_PDF_ENCRYPTED] PDF 已加密，桌面端支持输入密码解密预览 / This PDF is encrypted; unlock with password on Desktop',
    );
  }
  if (pageIndex < 0 || pageIndex >= info.pageCount) {
    throw new Error(
      `PDF 页码越界：请求第 ${pageIndex + 1} 页（共 ${info.pageCount} 页） / Page ${pageIndex + 1} out of range (total ${info.pageCount})`,
    );
  }

  const pageMeta = info.pages[pageIndex];
  const clampedDpi = Math.min(300, Math.max(72, Math.round(dpi || 144)));
  const widthPx = Math.min(4096, Math.max(64, Math.round((pageMeta.widthPt * clampedDpi) / 72)));
  const heightPx = Math.min(4096, Math.max(64, Math.round((pageMeta.heightPt * clampedDpi) / 72)));

  let fullText = '';
  try {
    fullText = normalizeExtracted(await extractPdfText(bytes));
  } catch {
    fullText = '';
  }

  // Distribute extracted text across pages cleanly when multiple pages exist.
  let pageText = fullText;
  if (info.pageCount > 1 && fullText) {
    const formFeedParts = fullText.split('\f');
    if (formFeedParts.length >= info.pageCount) {
      pageText = (formFeedParts[pageIndex] ?? '').trim();
    } else {
      const allLines = fullText.split('\n');
      const perPage = Math.max(1, Math.ceil(allLines.length / info.pageCount));
      pageText = allLines.slice(pageIndex * perPage, (pageIndex + 1) * perPage).join('\n').trim();
    }
  }

  const hasTextLayer = /\S/.test(pageText);
  const textPreview = pageText.slice(0, 400);

  const lines: string[] = [];
  lines.push(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${widthPx}" height="${heightPx}" viewBox="0 0 ${pageMeta.widthPt.toFixed(2)} ${pageMeta.heightPt.toFixed(2)}">`,
  );
  lines.push(
    `<rect x="0" y="0" width="${pageMeta.widthPt.toFixed(2)}" height="${pageMeta.heightPt.toFixed(2)}" fill="#FFFFFF" stroke="#CBD5E1" stroke-width="1"/>`,
  );
  if (hasTextLayer) {
    lines.push('<g fill="#0F172A" font-family="sans-serif" font-size="11">');
    let y = 36;
    for (const line of pageText.split('\n').slice(0, 120)) {
      const escaped = xmlEscapeSvg(line.trim());
      if (escaped) {
        lines.push(`<text x="32" y="${y.toFixed(1)}">${escaped}</text>`);
      }
      y += 15;
      if (y > pageMeta.heightPt - 20) break;
    }
    lines.push('</g>');
  } else {
    lines.push(
      `<text x="32" y="48" fill="#64748B" font-family="sans-serif" font-size="12">Page ${pageMeta.pageNumber} (No extractable text layer)</text>`,
    );
  }
  lines.push('</svg>');

  const svgMarkup = lines.join('');
  const svgBytes = new TextEncoder().encode(svgMarkup);
  const contentSha256 = sha256Hex(svgBytes);
  const dataUrl = `data:image/svg+xml;base64,${toBase64Utf8(svgMarkup)}`;

  return {
    pageIndex,
    pageNumber: pageMeta.pageNumber,
    pageCount: info.pageCount,
    widthPt: pageMeta.widthPt,
    heightPt: pageMeta.heightPt,
    widthPx,
    heightPx,
    hasTextLayer,
    textPreview,
    svgMarkup,
    dataUrl,
    contentSha256,
  };
}

/**
 * Pure-JS fallback visual page comparison between two PDF byte buffers (Web / HarmonyOS).
 */
export async function comparePdfPagesFallbackVisual(
  leftBytes: Uint8Array,
  rightBytes: Uint8Array,
  pageIndex: number,
  dpi = 144,
): Promise<PdfFallbackVisualDiff> {
  const leftInfo = inspectPdfPagesLite(leftBytes);
  const rightInfo = inspectPdfPagesLite(rightBytes);
  const left =
    pageIndex >= 0 && pageIndex < leftInfo.pageCount
      ? await renderPdfPageFallbackSvg(leftBytes, pageIndex, dpi)
      : null;
  const right =
    pageIndex >= 0 && pageIndex < rightInfo.pageCount
      ? await renderPdfPageFallbackSvg(rightBytes, pageIndex, dpi)
      : null;

  if (!left && !right) {
    throw new Error(
      `请求的第 ${pageIndex + 1} 页超出两侧 PDF 页数范围 / Requested page ${pageIndex + 1} is out of range for both PDFs`,
    );
  }
  const dimensionsMatch =
    left !== null &&
    right !== null &&
    Math.abs(left.widthPt - right.widthPt) <= 0.5 &&
    Math.abs(left.heightPt - right.heightPt) <= 0.5;
  const visualIdentical =
    left !== null && right !== null && left.contentSha256 === right.contentSha256;
  const textIdentical =
    left !== null && right !== null && left.textPreview === right.textPreview;

  let summary: string;
  if (visualIdentical) {
    summary = `第 ${pageIndex + 1} 页视觉与内容一致 / Page ${pageIndex + 1} is identical`;
  } else if (!left) {
    summary = `左侧缺少第 ${pageIndex + 1} 页 / Left PDF is missing page ${pageIndex + 1}`;
  } else if (!right) {
    summary = `右侧缺少第 ${pageIndex + 1} 页 / Right PDF is missing page ${pageIndex + 1}`;
  } else {
    summary = `第 ${pageIndex + 1} 页存在内容或版式差异 / Page ${pageIndex + 1} differs`;
  }

  return {
    pageIndex,
    leftPageCount: leftInfo.pageCount,
    rightPageCount: rightInfo.pageCount,
    left,
    right,
    dimensionsMatch,
    visualIdentical,
    textIdentical,
    summary,
  };
}
