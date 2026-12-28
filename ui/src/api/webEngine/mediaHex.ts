import type {
  DiffBoundingBox,
  HexBytePatch,
  HexDiffRange,
  HexPageResult,
  HexScanSummary,
  ImageCompareResult,
  ImageMetadataCompare,
  ImageMetadataDto,
  MetadataRow,
} from '../types';
import { tr as trWeb } from '../../i18n';
import {
  assertFullReadableWeb,
  base64ToBytes,
  bytesToBase64,
  friendlyReadError,
  getHarmonyBridge,
  isNativeFsPath,
  makeDemoImageDataUrl,
  SLICE_CHUNK_BYTES,
  statFileWeb,
} from './bridgeDemo';
import {
  openByteSourceWeb,
  readRawBytesWeb,
  sha256BytesWeb,
  writeRawBytesWeb,
} from './encodingBinary';

// ---------- Hex Compare Engine ----------

const MAX_HEX_DIFF_RANGES = 200000;

export async function scanHexDiffWeb(leftPath: string, rightPath: string): Promise<HexScanSummary> {
  const [ls, rs] = await Promise.all([openByteSourceWeb(leftPath), openByteSourceWeb(rightPath)]);
  const maxSize = Math.max(ls.size, rs.size);
  let diffBytes = 0;
  const diffRanges: HexDiffRange[] = [];
  let truncatedRanges = false;
  let start: number | null = null;
  const pushRange = (s: number, len: number) => {
    if (diffRanges.length < MAX_HEX_DIFF_RANGES) diffRanges.push({ startOffset: s, length: len });
    else truncatedRanges = true;
  };
  for (let base = 0; base < maxSize; base += SLICE_CHUNK_BYTES) {
    const len = Math.min(SLICE_CHUNK_BYTES, maxSize - base);
    const [lb, rb] = await Promise.all([
      base < ls.size ? ls.read(base, len) : Promise.resolve(new Uint8Array()),
      base < rs.size ? rs.read(base, len) : Promise.resolve(new Uint8Array()),
    ]);
    for (let k = 0; k < len; k++) {
      const l = k < lb.length ? lb[k] : -1;
      const r = k < rb.length ? rb[k] : -1;
      if (l !== r) {
        diffBytes++;
        if (start === null) start = base + k;
      } else if (start !== null) {
        pushRange(start, base + k - start);
        start = null;
      }
    }
  }
  if (start !== null) pushRange(start, maxSize - start);
  return { leftSize: ls.size, rightSize: rs.size, maxSize, diffBytes, diffRanges, truncatedRanges };
}

export async function readHexPageWeb(
  leftPath: string,
  rightPath: string,
  offset: number,
  pageSize: number,
): Promise<HexPageResult> {
  const harmony = getHarmonyBridge();
  if (
    harmony &&
    typeof harmony.statFileJson === 'function' &&
    typeof harmony.readFileSliceBase64 === 'function'
  ) {
    const readSide = async (p: string): Promise<{ size: number; bytes: Uint8Array }> => {
      if (!p) return { size: 0, bytes: new Uint8Array() };
      if (!isNativeFsPath(p)) {
        const full = await readRawBytesWeb(p);
        return { size: full.length, bytes: full.subarray(offset, offset + pageSize) };
      }
      try {
        const [statJson, sliceB64] = await Promise.all([
          harmony.statFileJson!(p),
          harmony.readFileSliceBase64!(p, offset, pageSize),
        ]);
        const stat = JSON.parse(statJson) as { size?: number };
        return {
          size: Number(stat.size) || 0,
          bytes: sliceB64 ? base64ToBytes(sliceB64) : new Uint8Array(),
        };
      } catch (err) {
        throw friendlyReadError(err);
      }
    };
    const [l, r] = await Promise.all([readSide(leftPath), readSide(rightPath)]);
    return {
      offset,
      pageSize,
      leftSize: l.size,
      rightSize: r.size,
      leftBytes: Array.from(l.bytes),
      rightBytes: Array.from(r.bytes),
    };
  }
  const readFallbackSide = async (p: string): Promise<Uint8Array> => {
    if (!p) return new Uint8Array();
    return readRawBytesWeb(p);
  };
  const [lb, rb] = await Promise.all([readFallbackSide(leftPath), readFallbackSide(rightPath)]);
  return {
    offset,
    pageSize,
    leftSize: lb.length,
    rightSize: rb.length,
    leftBytes: Array.from(lb.subarray(offset, offset + pageSize)),
    rightBytes: Array.from(rb.subarray(offset, offset + pageSize)),
  };
}

export async function readHexSliceWeb(
  path: string,
  offset: number,
  len: number,
): Promise<{ size: number; bytes: number[] }> {
  if (!path) return { size: 0, bytes: [] };
  const h = getHarmonyBridge();
  if (
    h &&
    isNativeFsPath(path) &&
    typeof h.statFileJson === 'function' &&
    typeof h.readFileSliceBase64 === 'function'
  ) {
    try {
      const [statJson, sliceB64] = await Promise.all([
        h.statFileJson(path),
        h.readFileSliceBase64(path, offset, len),
      ]);
      const stat = JSON.parse(statJson) as { size?: number };
      return {
        size: Number(stat.size) || 0,
        bytes: sliceB64 ? Array.from(base64ToBytes(sliceB64)) : [],
      };
    } catch (err) {
      throw friendlyReadError(err);
    }
  }
  const src = await openByteSourceWeb(path);
  const chunk = await src.read(offset, len);
  return { size: src.size, bytes: Array.from(chunk) };
}

export async function findHexPatternWeb(
  path: string,
  pattern: number[],
  startOffset: number,
): Promise<number | null> {
  if (!pattern || pattern.length === 0) return null;
  const pat = pattern.map((b) => b & 0xff);
  const first = pat[0];
  const src = await openByteSourceWeb(path);
  const start = Math.max(0, Math.floor(startOffset) || 0);
  const overlap = pat.length - 1;
  for (let base = start; base + pat.length <= src.size; base += SLICE_CHUNK_BYTES) {
    // Read chunk plus (pattern.length - 1) overlap bytes so matches spanning chunk boundaries are found
    const bytes = await src.read(base, SLICE_CHUNK_BYTES + overlap);
    const lastStart = Math.min(SLICE_CHUNK_BYTES - 1, bytes.length - pat.length);
    let i = bytes.indexOf(first, 0);
    while (i >= 0 && i <= lastStart) {
      let ok = true;
      for (let j = 1; j < pat.length; j++) {
        if (bytes[i + j] !== pat[j]) {
          ok = false;
          break;
        }
      }
      if (ok) return base + i;
      i = bytes.indexOf(first, i + 1);
    }
    if (bytes.length < SLICE_CHUNK_BYTES + overlap) break;
  }
  return null;
}

function groupHexPatchRuns(patches: HexBytePatch[]): Array<{ offset: number; bytes: Uint8Array }> {
  const byOffset = new Map<number, number>();
  for (const p of patches) {
    const off = Math.floor(Number(p.offset));
    if (!Number.isFinite(off) || off < 0) continue;
    byOffset.set(off, p.value & 0xff); // last write wins
  }
  const offsets = Array.from(byOffset.keys()).sort((a, b) => a - b);
  const runs: Array<{ offset: number; bytes: Uint8Array }> = [];
  let i = 0;
  while (i < offsets.length) {
    let j = i;
    while (j + 1 < offsets.length && offsets[j + 1] === offsets[j] + 1) j++;
    const bytes = new Uint8Array(j - i + 1);
    for (let k = i; k <= j; k++) bytes[k - i] = byOffset.get(offsets[k])!;
    runs.push({ offset: offsets[i], bytes });
    i = j + 1;
  }
  return runs;
}

export async function patchHexFileWeb(path: string, patches: HexBytePatch[]): Promise<number> {
  if (path.startsWith('git::') || path.includes('!/')) {
    throw new Error('无法直接覆盖只读虚拟路径（Git 历史版本或压缩包条目） / Cannot overwrite a read-only item (Git history version or archive entry)');
  }
  const runs = groupHexPatchRuns(patches || []);
  const harmony = getHarmonyBridge();
  if (harmony && isNativeFsPath(path) && typeof harmony.patchFileBytes === 'function') {
    // In-place patch: never truncates or rewrites the whole file
    const st = await statFileWeb(path, true);
    const curSize = st ? st.size : 0;
    if (runs.length === 0) return curSize;
    const payload = runs.map((r) => ({ offset: r.offset, bytesBase64: bytesToBase64(r.bytes) }));
    const ok = await harmony.patchFileBytes(path, JSON.stringify(payload));
    if (!ok) {
      throw new Error('保存失败，文件未被修改 / Save failed — the file was not changed');
    }
    const last = runs[runs.length - 1];
    return Math.max(curSize, last.offset + last.bytes.length);
  }
  // Fallback: full read → modify → full write. Never write if the original could not be read completely.
  let orig: Uint8Array;
  try {
    orig = await readRawBytesWeb(path);
  } catch (err) {
    const base = friendlyReadError(err).message;
    throw new Error(`无法读取原文件，已取消保存以免损坏文件 / Cannot read the original file — save cancelled to protect it（${base}）`);
  }
  const st = await statFileWeb(path);
  if (st && st.size !== orig.length) {
    throw new Error('原文件读取不完整，已取消保存以免损坏文件 / The original file was not read completely — save cancelled to protect it');
  }
  if (runs.length === 0) return orig.length;
  const last = runs[runs.length - 1];
  const maxEnd = Math.max(orig.length, last.offset + last.bytes.length);
  const next = new Uint8Array(maxEnd);
  next.set(orig, 0);
  for (const r of runs) next.set(r.bytes, r.offset);
  await writeRawBytesWeb(path, next);
  return next.length;
}

// ---------- Picture Compare Engine (Canvas 2D Pixel Diff) ----------

function loadImg(url: string, label = ''): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => {
      const suffix = label ? ` (${label})` : '';
      reject(
        new Error(
          trWeb(
            `图片解码失败${suffix}：文件可能已损坏或格式不受支持`,
            `Failed to decode image${suffix}: file may be corrupted or an unsupported format`,
          ),
        ),
      );
    };
    img.src = url;
  });
}

function inspectImagePixelProps(
  format: string,
  rawBytes: Uint8Array | null,
  pixels: ImageData,
): { colorType: string; bitsPerPixel: number; hasAlpha: boolean } {
  const fmt = format.toUpperCase();
  if (fmt === 'JPEG' || fmt === 'JPG' || fmt === 'BMP') {
    return { colorType: 'Rgb8', bitsPerPixel: 24, hasAlpha: false };
  }
  // Scan rendered alpha channel for actual transparency
  let hasTransparentPixel = false;
  const data = pixels.data;
  for (let i = 3; i < data.length; i += 4) {
    if (data[i] < 255) {
      hasTransparentPixel = true;
      break;
    }
  }
  if (
    fmt === 'PNG' &&
    rawBytes &&
    rawBytes.length >= 26 &&
    rawBytes[0] === 0x89 &&
    rawBytes[1] === 0x50 &&
    rawBytes[2] === 0x4e &&
    rawBytes[3] === 0x47 &&
    rawBytes[12] === 0x49 &&
    rawBytes[13] === 0x48 &&
    rawBytes[14] === 0x44 &&
    rawBytes[15] === 0x52
  ) {
    const bitDepth = rawBytes[24] || 8;
    const pngColorType = rawBytes[25];
    if (pngColorType === 0) {
      return {
        colorType: bitDepth === 16 ? 'L16' : 'L8',
        bitsPerPixel: hasTransparentPixel ? 32 : bitDepth,
        hasAlpha: hasTransparentPixel,
      };
    }
    if (pngColorType === 2) {
      return {
        colorType: hasTransparentPixel ? 'Rgba8' : bitDepth === 16 ? 'Rgb16' : 'Rgb8',
        bitsPerPixel: hasTransparentPixel ? bitDepth * 4 : bitDepth * 3,
        hasAlpha: hasTransparentPixel,
      };
    }
    if (pngColorType === 4) {
      return {
        colorType: bitDepth === 16 ? 'La16' : 'La8',
        bitsPerPixel: bitDepth * 2,
        hasAlpha: true,
      };
    }
    if (pngColorType === 6) {
      return {
        colorType: bitDepth === 16 ? 'Rgba16' : 'Rgba8',
        bitsPerPixel: bitDepth * 4,
        hasAlpha: true,
      };
    }
  }
  return {
    colorType: hasTransparentPixel ? 'Rgba8' : 'Rgb8',
    bitsPerPixel: hasTransparentPixel ? 32 : 24,
    hasAlpha: hasTransparentPixel,
  };
}

interface LoadedImageInfo {
  path: string;
  url: string;
  size: number;
  format: string;
  sha256: string;
  img: HTMLImageElement;
  pixels: ImageData;
  colorType: string;
  bitsPerPixel: number;
  hasAlpha: boolean;
}

async function loadImageForCompareWeb(
  p: string,
  side: 'left' | 'right',
): Promise<LoadedImageInfo> {
  let url: string;
  let size: number;
  let format: string;
  let sha256: string;
  let rawBytes: Uint8Array | null = null;

  if (p.startsWith('demo://images/')) {
    url = makeDemoImageDataUrl(p.includes('before') || side === 'left' ? 'left' : 'right');
    const b64Part = url.split(',')[1] || '';
    rawBytes = base64ToBytes(b64Part);
    size = rawBytes.length;
    format = 'PNG';
    sha256 = await sha256BytesWeb(rawBytes);
  } else if (p.startsWith('data:image/')) {
    const m = /^data:image\/([a-z0-9+.-]+);base64,/i.exec(p);
    const b64Part = p.split(',')[1] || '';
    rawBytes = base64ToBytes(b64Part);
    url = p;
    size = rawBytes.length;
    format = (m?.[1] || 'PNG').toUpperCase();
    sha256 = await sha256BytesWeb(rawBytes);
  } else {
    await assertFullReadableWeb(p);
    rawBytes = await readRawBytesWeb(p);
    const sniffed = sniffImageFormatAndMime(p, rawBytes);
    format = sniffed.format;
    sha256 = await sha256BytesWeb(rawBytes);
    url = `data:${sniffed.mime};base64,${bytesToBase64(rawBytes)}`;
    size = rawBytes.length;
  }

  const label = p.startsWith('data:') ? side : p.split(/[\\/]/).pop() || p;
  const img = await loadImg(url, label);
  const w = img.naturalWidth;
  const h = img.naturalHeight;
  const MAX_IMAGE_COMPARE_PIXELS = 64_000_000;
  if (!(w > 0 && h > 0)) {
    throw new Error(
      trWeb(
        `图片尺寸无效（${w} × ${h}）：${label}`,
        `Invalid image dimensions (${w} × ${h}) for ${label}`,
      ),
    );
  }
  if (w * h > MAX_IMAGE_COMPARE_PIXELS) {
    throw new Error(
      trWeb(
        `图片分辨率过高（${w} × ${h}，超过 6400 万像素安全上限）：${label}`,
        `Image resolution too large (${w} × ${h}, exceeds 64 MP safety limit) for ${label}`,
      ),
    );
  }
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  const ctx = c.getContext('2d');
  if (!ctx) {
    throw new Error(
      trWeb(
        '无法初始化 2D 画布上下文以进行图片对比',
        'Failed to initialize 2D canvas context for image comparison',
      ),
    );
  }
  ctx.drawImage(img, 0, 0);
  const pixels = ctx.getImageData(0, 0, w, h);
  const props = inspectImagePixelProps(format, rawBytes, pixels);
  return {
    path: p,
    url,
    size,
    format,
    sha256,
    img,
    pixels,
    colorType: props.colorType,
    bitsPerPixel: props.bitsPerPixel,
    hasAlpha: props.hasAlpha,
  };
}

function sniffImageFormatAndMime(path: string, bytes: Uint8Array): { format: string; mime: string } {
  if (bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    return { format: 'PNG', mime: 'image/png' };
  }
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return { format: 'JPEG', mime: 'image/jpeg' };
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x46 &&
    bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50
  ) {
    return { format: 'WEBP', mime: 'image/webp' };
  }
  if (bytes.length >= 6 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) {
    return { format: 'GIF', mime: 'image/gif' };
  }
  if (bytes.length >= 2 && bytes[0] === 0x42 && bytes[1] === 0x4d) {
    return { format: 'BMP', mime: 'image/bmp' };
  }
  if (bytes.length >= 4 && bytes[0] === 0x00 && bytes[1] === 0x00 && bytes[2] === 0x01 && bytes[3] === 0x00) {
    return { format: 'ICO', mime: 'image/x-icon' };
  }
  const ext = (path.split('.').pop() || 'png').toLowerCase();
  if (ext === 'jpg' || ext === 'jpeg') return { format: 'JPEG', mime: 'image/jpeg' };
  if (ext === 'webp') return { format: 'WEBP', mime: 'image/webp' };
  if (ext === 'gif') return { format: 'GIF', mime: 'image/gif' };
  if (ext === 'bmp') return { format: 'BMP', mime: 'image/bmp' };
  if (ext === 'ico') return { format: 'ICO', mime: 'image/x-icon' };
  if (ext === 'svg') return { format: 'SVG', mime: 'image/svg+xml' };
  if (ext === 'avif') return { format: 'AVIF', mime: 'image/avif' };
  return { format: 'PNG', mime: 'image/png' };
}

export async function compareImagesWeb(
  leftPath: string,
  rightPath: string,
  tolerance: number,
  ignoreAlpha: boolean,
): Promise<ImageCompareResult> {
  const [lInfo, rInfo] = await Promise.all([
    loadImageForCompareWeb(leftPath, 'left'),
    loadImageForCompareWeb(rightPath, 'right'),
  ]);
  const lImg = lInfo.img;
  const rImg = rInfo.img;
  const lData = lInfo.pixels;
  const rData = rInfo.pixels;

  const outW = Math.max(lImg.naturalWidth, rImg.naturalWidth, 1);
  const outH = Math.max(lImg.naturalHeight, rImg.naturalHeight, 1);
  if (outW * outH > 64_000_000) {
    throw new Error(
      trWeb(
        `组合画布分辨率过高（${outW} × ${outH}，超过 6400 万像素安全上限）`,
        `Combined diff canvas too large (${outW} × ${outH}, exceeds 64 MP safety limit)`,
      ),
    );
  }

  const diffCanvas = document.createElement('canvas');
  diffCanvas.width = outW;
  diffCanvas.height = outH;
  const dCtx = diffCanvas.getContext('2d');
  if (!dCtx) {
    throw new Error(
      trWeb(
        '无法初始化 2D 画布上下文以生成差异图',
        'Failed to initialize 2D canvas context for diff image rendering',
      ),
    );
  }
  const out = dCtx.createImageData(outW, outH);

  let mismatched = 0;
  let maxDelta = 0;
  let minX = outW;
  let minY = outH;
  let maxX = -1;
  let maxY = -1;

  for (let y = 0; y < outH; y++) {
    for (let x = 0; x < outW; x++) {
      const di = (y * outW + x) * 4;
      const inL = x < lImg.naturalWidth && y < lImg.naturalHeight;
      const inR = x < rImg.naturalWidth && y < rImg.naturalHeight;
      if (inL && inR) {
        const li = (y * lImg.naturalWidth + x) * 4;
        const ri = (y * rImg.naturalWidth + x) * 4;
        const dr = Math.abs(lData.data[li] - rData.data[ri]);
        const dg = Math.abs(lData.data[li + 1] - rData.data[ri + 1]);
        const db = Math.abs(lData.data[li + 2] - rData.data[ri + 2]);
        const da = ignoreAlpha ? 0 : Math.abs(lData.data[li + 3] - rData.data[ri + 3]);
        const delta = Math.max(dr, dg, db, da);
        if (delta > maxDelta) maxDelta = delta;
        if (delta > tolerance) {
          mismatched++;
          if (x < minX) minX = x;
          if (y < minY) minY = y;
          if (x > maxX) maxX = x;
          if (y > maxY) maxY = y;
          out.data[di] = Math.min(255, 160 + Math.round((delta * 95) / 255));
          out.data[di + 1] = 36;
          out.data[di + 2] = 56;
          out.data[di + 3] = 255;
        } else {
          const lum = (lData.data[li] * 77 + lData.data[li + 1] * 150 + lData.data[li + 2] * 29) >> 8;
          const m = Math.min(255, Math.floor(lum / 2) + 24);
          out.data[di] = m;
          out.data[di + 1] = m;
          out.data[di + 2] = m;
          out.data[di + 3] = 255;
        }
      } else if (!inL && !inR) {
        out.data[di] = 0;
        out.data[di + 1] = 0;
        out.data[di + 2] = 0;
        out.data[di + 3] = 0;
      } else {
        mismatched++;
        maxDelta = 255;
        if (x < minX) minX = x;
        if (y < minY) minY = y;
        if (x > maxX) maxX = x;
        if (y > maxY) maxY = y;
        out.data[di] = 56;
        out.data[di + 1] = 189;
        out.data[di + 2] = 248;
        out.data[di + 3] = 255;
      }
    }
  }
  dCtx.putImageData(out, 0, 0);

  const totalPixels = outW * outH;
  const sameDimensions = lImg.naturalWidth === rImg.naturalWidth && lImg.naturalHeight === rImg.naturalHeight;
  const diffBbox: DiffBoundingBox | null =
    mismatched > 0 && maxX >= minX && maxY >= minY
      ? { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1, pixelCount: mismatched }
      : null;
  return {
    left: {
      path: leftPath,
      width: lImg.naturalWidth,
      height: lImg.naturalHeight,
      format: lInfo.format,
      colorType: lInfo.colorType,
      fileSize: lInfo.size,
      sha256: lInfo.sha256,
      dataUrl: lInfo.url,
    },
    right: {
      path: rightPath,
      width: rImg.naturalWidth,
      height: rImg.naturalHeight,
      format: rInfo.format,
      colorType: rInfo.colorType,
      fileSize: rInfo.size,
      sha256: rInfo.sha256,
      dataUrl: rInfo.url,
    },
    diffDataUrl: diffCanvas.toDataURL('image/png'),
    stats: {
      totalPixels,
      mismatchedPixels: mismatched,
      mismatchPercent: totalPixels === 0 ? 0 : (mismatched / totalPixels) * 100,
      maxChannelDelta: maxDelta,
      identical: sameDimensions && mismatched === 0,
      sameDimensions,
      diffBbox,
    },
  };
}

export async function compareImageMetadataWeb(
  leftPath: string,
  rightPath: string,
): Promise<ImageMetadataCompare> {
  const [lInfo, rInfo] = await Promise.all([
    loadImageForCompareWeb(leftPath, 'left'),
    loadImageForCompareWeb(rightPath, 'right'),
  ]);
  const toMeta = (m: LoadedImageInfo): ImageMetadataDto => ({
    path: m.path,
    format: m.format,
    width: m.img.naturalWidth,
    height: m.img.naturalHeight,
    colorType: m.colorType,
    bitsPerPixel: m.bitsPerPixel,
    hasAlpha: m.hasAlpha,
    fileSize: m.size,
    sha256: m.sha256,
    exif: [],
  });
  const left = toMeta(lInfo);
  const right = toMeta(rInfo);
  const yesNo = (v: boolean) => (v ? trWeb('是', 'Yes') : trWeb('否', 'No'));
  const specs: Array<[string, string, string, string]> = [
    ['format', trWeb('格式', 'Format'), left.format, right.format],
    ['dimensions', trWeb('尺寸', 'Dimensions'), `${left.width} × ${left.height}`, `${right.width} × ${right.height}`],
    ['colorType', trWeb('色彩类型', 'Color Type'), left.colorType, right.colorType],
    ['bitsPerPixel', trWeb('色深 (位/像素)', 'Bits/Pixel'), String(left.bitsPerPixel), String(right.bitsPerPixel)],
    ['hasAlpha', trWeb('Alpha 通道', 'Alpha Channel'), yesNo(left.hasAlpha), yesNo(right.hasAlpha)],
    ['fileSize', trWeb('文件大小', 'File Size'), String(left.fileSize), String(right.fileSize)],
  ];
  const rows: MetadataRow[] = specs.map(([key, label, lv, rv]) => ({
    key,
    group: 'basic',
    label,
    left: lv,
    right: rv,
    differs: lv !== rv,
  }));
  return {
    left,
    right,
    rows,
    differingRows: rows.filter((r) => r.differs).length,
  };
}

