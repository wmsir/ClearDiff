/**
 * Pure image comparison analysis helpers:
 * - Color channel isolation (RGB / R / G / B / Alpha / Luma)
 * - Dual RGB + Luminance 256-bin histograms
 * - Non-destructive rotation (0/90/180/270) & horizontal/vertical flip coordinate transforms
 * - Client-side SSIM (Rec.709 8x8 luma block) & PSNR (RGB MSE) quality metrics + formatters
 */

export type ColorChannelMode = 'rgb' | 'r' | 'g' | 'b' | 'a' | 'luma';
export type RotationDeg = 0 | 90 | 180 | 270;

export interface ImageQualityMetrics {
  ssim: number;
  psnrDb: number | null;
}

export interface ChannelHistogram {
  r: Uint32Array;
  g: Uint32Array;
  b: Uint32Array;
  luma: Uint32Array;
  maxCount: number;
  pixelCount: number;
  meanLuma: number;
  stdLuma: number;
}

/**
 * Computes 256-bin R, G, B, and BT.601 luminance histograms from an RGBA pixel buffer.
 */
export function computeRgbHistogram(rgba: Uint8ClampedArray, width: number, height: number): ChannelHistogram {
  const r = new Uint32Array(256);
  const g = new Uint32Array(256);
  const b = new Uint32Array(256);
  const luma = new Uint32Array(256);
  const pixelCount = Math.max(0, Math.min(width * height, Math.floor(rgba.length / 4)));

  let sumLuma = 0;
  let sumLumaSq = 0;
  for (let i = 0; i < pixelCount; i++) {
    const off = i * 4;
    const rv = rgba[off];
    const gv = rgba[off + 1];
    const bv = rgba[off + 2];
    const lv = Math.min(255, Math.round(0.299 * rv + 0.587 * gv + 0.114 * bv));
    r[rv]++;
    g[gv]++;
    b[bv]++;
    luma[lv]++;
    sumLuma += lv;
    sumLumaSq += lv * lv;
  }

  let maxCount = 1;
  for (let i = 0; i < 256; i++) {
    if (r[i] > maxCount) maxCount = r[i];
    if (g[i] > maxCount) maxCount = g[i];
    if (b[i] > maxCount) maxCount = b[i];
  }

  const meanLuma = pixelCount > 0 ? sumLuma / pixelCount : 0;
  const variance = pixelCount > 0 ? Math.max(0, sumLumaSq / pixelCount - meanLuma * meanLuma) : 0;
  return {
    r,
    g,
    b,
    luma,
    maxCount,
    pixelCount,
    meanLuma,
    stdLuma: Math.sqrt(variance),
  };
}

/**
 * Generates an SVG polygon points string for a 256-bin channel histogram inside (width x height).
 * Uses mild log compression (optional) or linear scaling so low peaks remain visible.
 */
export function histogramToSvgPoints(
  bins: Uint32Array,
  maxCount: number,
  svgWidth = 256,
  svgHeight = 72,
): string {
  const denom = Math.max(1, maxCount);
  const pts: string[] = [`0,${svgHeight}`];
  for (let i = 0; i < 256; i++) {
    const x = ((i / 255) * svgWidth).toFixed(1);
    const norm = bins[i] / denom;
    const y = (svgHeight - norm * (svgHeight - 3)).toFixed(1);
    pts.push(`${x},${y}`);
  }
  pts.push(`${svgWidth},${svgHeight}`);
  return pts.join(' ');
}

/**
 * Produces an RGBA pixel array isolating a single channel as high-contrast grayscale
 * (or passes through RGB unchanged when mode === 'rgb').
 */
export function isolateColorChannelRgba(
  src: Uint8ClampedArray,
  mode: ColorChannelMode,
): Uint8ClampedArray {
  if (mode === 'rgb') return new Uint8ClampedArray(src);
  const out = new Uint8ClampedArray(src.length);
  for (let i = 0; i < src.length; i += 4) {
    let v = 0;
    if (mode === 'r') v = src[i];
    else if (mode === 'g') v = src[i + 1];
    else if (mode === 'b') v = src[i + 2];
    else if (mode === 'a') v = src[i + 3];
    else v = Math.min(255, Math.round(0.299 * src[i] + 0.587 * src[i + 1] + 0.114 * src[i + 2]));
    out[i] = v;
    out[i + 1] = v;
    out[i + 2] = v;
    out[i + 3] = 255;
  }
  return out;
}

/**
 * Maps a point in screen-oriented display-stage coordinates `(sx, sy)` back to raw image pixel
 * coordinates `(imgX, imgY)` under CSS transform:
 * `translate(cx, cy) rotate(rotationDeg) scale(fx, fy) translate(-cx, -cy)`.
 */
export function displayToImageCoords(
  sx: number,
  sy: number,
  stageW: number,
  stageH: number,
  rotationDeg: RotationDeg,
  flipH: boolean,
  flipV: boolean,
): { imgX: number; imgY: number } {
  const cx = stageW / 2;
  const cy = stageH / 2;
  const rx = sx - cx;
  const ry = sy - cy;

  let a = rx;
  let b = ry;
  if (rotationDeg === 90) {
    a = ry;
    b = -rx;
  } else if (rotationDeg === 180) {
    a = -rx;
    b = -ry;
  } else if (rotationDeg === 270) {
    a = -ry;
    b = rx;
  }

  const u = flipH ? -a : a;
  const v = flipV ? -b : b;
  return { imgX: cx + u, imgY: cy + v };
}

/**
 * Forward map from raw image coordinates `(imgX, imgY)` to display-stage coordinates `(sx, sy)`.
 */
export function imageToDisplayCoords(
  imgX: number,
  imgY: number,
  stageW: number,
  stageH: number,
  rotationDeg: RotationDeg,
  flipH: boolean,
  flipV: boolean,
): { sx: number; sy: number } {
  const cx = stageW / 2;
  const cy = stageH / 2;
  const a = flipH ? -(imgX - cx) : imgX - cx;
  const b = flipV ? -(imgY - cy) : imgY - cy;

  let rx = a;
  let ry = b;
  if (rotationDeg === 90) {
    rx = -b;
    ry = a;
  } else if (rotationDeg === 180) {
    rx = -a;
    ry = -b;
  } else if (rotationDeg === 270) {
    rx = b;
    ry = -a;
  }

  return { sx: cx + rx, sy: cy + ry };
}

/**
 * Computes client-side fallback Structural Similarity Index (SSIM, 8x8 Rec.709 luminance blocks)
 * and Peak Signal-to-Noise Ratio (PSNR, RGB MSE in dB) across the overlapping region of two RGBA buffers.
 * Returns `{ ssim: 1.0, psnrDb: null }` (infinity dB) when the overlapping RGB pixels are identical.
 */
export function computeSsimPsnr(
  leftRgba: Uint8ClampedArray | Uint8Array,
  leftW: number,
  leftH: number,
  rightRgba: Uint8ClampedArray | Uint8Array,
  rightW: number,
  rightH: number,
): ImageQualityMetrics {
  const lw = Math.floor(Number(leftW) || 0);
  const lh = Math.floor(Number(leftH) || 0);
  const rw = Math.floor(Number(rightW) || 0);
  const rh = Math.floor(Number(rightH) || 0);
  const w = Math.min(lw, rw);
  const h = Math.min(lh, rh);
  if (w <= 0 || h <= 0) {
    return { ssim: 0, psnrDb: 0 };
  }
  if (leftRgba.length < lw * lh * 4 || rightRgba.length < rw * rh * 4) {
    return { ssim: 0, psnrDb: 0 };
  }

  const pixelCount = w * h;
  let sumSq = 0;
  for (let y = 0; y < h; y++) {
    let li = y * lw * 4;
    let ri = y * rw * 4;
    for (let x = 0; x < w; x++) {
      const dr = leftRgba[li] - rightRgba[ri];
      const dg = leftRgba[li + 1] - rightRgba[ri + 1];
      const db = leftRgba[li + 2] - rightRgba[ri + 2];
      sumSq += dr * dr + dg * dg + db * db;
      li += 4;
      ri += 4;
    }
  }

  if (sumSq === 0) {
    return { ssim: 1.0, psnrDb: null };
  }

  const mse = sumSq / (pixelCount * 3);
  const psnrRaw = 10 * Math.log10((255 * 255) / mse);
  const psnrDb = Math.round(psnrRaw * 100) / 100;

  const C1 = 6.5025; // (0.01 * 255)^2
  const C2 = 58.5225; // (0.03 * 255)^2
  const blockSize = 8;
  let ssimSum = 0;
  let blockCount = 0;

  for (let by = 0; by < h; by += blockSize) {
    const yEnd = Math.min(h, by + blockSize);
    for (let bx = 0; bx < w; bx += blockSize) {
      const xEnd = Math.min(w, bx + blockSize);
      const n = (xEnd - bx) * (yEnd - by);
      let sumX = 0;
      let sumY = 0;
      let sumXX = 0;
      let sumYY = 0;
      let sumXY = 0;

      for (let y = by; y < yEnd; y++) {
        let li = (y * lw + bx) * 4;
        let ri = (y * rw + bx) * 4;
        for (let x = bx; x < xEnd; x++) {
          const lx = 0.2126 * leftRgba[li] + 0.7152 * leftRgba[li + 1] + 0.0722 * leftRgba[li + 2];
          const ry = 0.2126 * rightRgba[ri] + 0.7152 * rightRgba[ri + 1] + 0.0722 * rightRgba[ri + 2];
          sumX += lx;
          sumY += ry;
          sumXX += lx * lx;
          sumYY += ry * ry;
          sumXY += lx * ry;
          li += 4;
          ri += 4;
        }
      }

      const muX = sumX / n;
      const muY = sumY / n;
      const varX = Math.max(0, sumXX / n - muX * muX);
      const varY = Math.max(0, sumYY / n - muY * muY);
      const covXY = sumXY / n - muX * muY;

      const num = (2 * muX * muY + C1) * (2 * covXY + C2);
      const den = (muX * muX + muY * muY + C1) * (varX + varY + C2);
      ssimSum += den > 0 ? num / den : 1.0;
      blockCount++;
    }
  }

  const meanSsim = blockCount > 0 ? ssimSum / blockCount : 1.0;
  const clamped = Math.max(0, Math.min(1, meanSsim));
  const ssim = Math.round(clamped * 10_000) / 10_000;
  return { ssim, psnrDb };
}

export function formatSsimDisplay(ssim: number | null | undefined): string {
  if (typeof ssim !== 'number' || !Number.isFinite(ssim)) return '—';
  const clamped = Math.max(0, Math.min(1, ssim));
  return `${clamped.toFixed(4)} (${(clamped * 100).toFixed(2)}%)`;
}

export function formatPsnrDisplay(psnrDb: number | null | undefined, identical = false): string {
  if (typeof psnrDb === 'number') {
    if (!Number.isFinite(psnrDb)) return '∞ dB';
    return `${psnrDb.toFixed(2)} dB`;
  }
  return identical ? '∞ dB' : '—';
}

export function ssimQualityTone(ssim: number | null | undefined): 'green' | 'amber' | 'red' | '' {
  if (typeof ssim !== 'number' || !Number.isFinite(ssim)) return '';
  if (ssim >= 0.98) return 'green';
  if (ssim >= 0.9) return 'amber';
  return 'red';
}

export function psnrQualityTone(
  psnrDb: number | null | undefined,
  identical = false,
): 'green' | 'amber' | 'red' | '' {
  if (identical) return 'green';
  if (typeof psnrDb !== 'number') return '';
  if (!Number.isFinite(psnrDb) || psnrDb >= 40) return 'green';
  if (psnrDb >= 28) return 'amber';
  return 'red';
}
