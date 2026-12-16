/**
 * Pure image comparison analysis helpers:
 * - Color channel isolation (RGB / R / G / B / Alpha / Luma)
 * - Dual RGB + Luminance 256-bin histograms
 * - Non-destructive rotation (0/90/180/270) & horizontal/vertical flip coordinate transforms
 */

export type ColorChannelMode = 'rgb' | 'r' | 'g' | 'b' | 'a' | 'luma';
export type RotationDeg = 0 | 90 | 180 | 270;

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
