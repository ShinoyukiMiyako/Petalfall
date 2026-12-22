// 无画廊图时由资源自身图标派生的卡面视觉底纹：
// 1. 16×16 离屏采样主副双色（按地址缓存），跳过透明像素，全灰阶时保留低饱和灰调肌理，无有效像素或无画布能力时回退资源色相；
// 2. 按日樱（高明度浅柔底）与夜樱（深邃暗底）钳制明度与饱和度，铺斜向底色加两团偏心径向柔光；
// 3. 在顶栏偏右侧以低不透明度叠绘局部放大图标轮廓（小尺寸像素图保持硬边像素感，高清图平滑），经水平渐隐遮罩融入底色。

import { useSyncExternalStore } from "react";

export interface ToneStop {
  /** 色相，0-360。 */
  h: number;
  /** 原始采样饱和度，0-100。 */
  s: number;
}

export interface IconPalette {
  primary: ToneStop;
  secondary: ToneStop;
  /** 有效不透明像素是否全为无彩度灰阶。 */
  grayscale: boolean;
}

export interface IconBackdropOptions {
  /** 图片地址，用于缓存主副色采样结果，避免改宽或切换明暗时重复读像素。 */
  cacheKey?: string | null;
  /** 源图原始像素宽度；缺省取位图自身宽度。不超过 64 时关闭插值平滑保留像素块感。 */
  naturalWidth?: number;
}

const SAMPLE_SIZE = 16;
const ALPHA_MIN = 48;
const HUE_BINS = 18;
const BIN_DEG = 360 / HUE_BINS;
const PALETTE_CACHE_LIMIT = 512;

const paletteCache = new Map<string, IconPalette>();

function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

export function normalizeHue(h: number): number {
  return ((h % 360) + 360) % 360;
}

export function hueDistance(a: number, b: number): number {
  const diff = Math.abs(normalizeHue(a) - normalizeHue(b));
  return diff > 180 ? 360 - diff : diff;
}

/** 无法读取像素或全透明时的回退双色：取资源色相与顺延 28° 的邻近色相。 */
export function fallbackIconPalette(fallbackHue: number): IconPalette {
  const h1 = normalizeHue(fallbackHue);
  const h2 = normalizeHue(h1 + 28);
  return {
    primary: { h: h1, s: 56 },
    secondary: { h: h2, s: 48 },
    grayscale: false,
  };
}

/** 清空图标主副色缓存（供测试隔离使用）。 */
export function clearIconPaletteCache(): void {
  paletteCache.clear();
}

function rgbToHsl(r: number, g: number, b: number): { h: number; s: number; l: number; chroma: number } {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const chroma = max - min;
  const l = (max + min) / 2;
  if (chroma < 1e-4) return { h: 0, s: 0, l: l * 100, chroma: 0 };
  const s = chroma / (1 - Math.abs(2 * l - 1));
  let sector: number;
  if (max === rn) sector = ((gn - bn) / chroma) % 6;
  else if (max === gn) sector = (bn - rn) / chroma + 2;
  else sector = (rn - gn) / chroma + 4;
  return {
    h: normalizeHue(sector * 60),
    s: clamp(s * 100, 0, 100),
    l: clamp(l * 100, 0, 100),
    chroma,
  };
}

type ScratchCanvas = OffscreenCanvas | HTMLCanvasElement;
type ScratchContext = OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D;

function createScratchCanvas(width: number, height: number): { canvas: ScratchCanvas; ctx: ScratchContext } | null {
  try {
    if (typeof OffscreenCanvas !== "undefined") {
      const canvas = new OffscreenCanvas(width, height);
      const ctx = canvas.getContext("2d");
      if (ctx !== null) return { canvas, ctx };
    }
    if (typeof document !== "undefined") {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (ctx !== null) return { canvas, ctx };
    }
  } catch {
    return null;
  }
  return null;
}

function sourceDimensions(source: CanvasImageSource): { width: number; height: number } | null {
  const candidate = source as { width?: unknown; height?: unknown; naturalWidth?: unknown; naturalHeight?: unknown };
  const rawW = typeof candidate.width === "number" ? candidate.width : typeof candidate.naturalWidth === "number" ? candidate.naturalWidth : 0;
  const rawH = typeof candidate.height === "number" ? candidate.height : typeof candidate.naturalHeight === "number" ? candidate.naturalHeight : 0;
  if (rawW <= 0 || rawH <= 0) return null;
  return { width: rawW, height: rawH };
}

function sampleIconPixels(bitmap: CanvasImageSource): Uint8ClampedArray | null {
  const dims = sourceDimensions(bitmap);
  if (dims === null) return null;
  const scratch = createScratchCanvas(SAMPLE_SIZE, SAMPLE_SIZE);
  if (scratch === null) return null;
  const { ctx } = scratch;
  if (typeof ctx.drawImage !== "function" || typeof ctx.getImageData !== "function") return null;
  try {
    ctx.clearRect?.(0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    ctx.drawImage(bitmap, 0, 0, dims.width, dims.height, 0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    const imageData = ctx.getImageData(0, 0, SAMPLE_SIZE, SAMPLE_SIZE);
    return imageData?.data ?? null;
  } catch {
    return null;
  }
}

/** 从 RGBA 像素数组聚类出主副双色；无不透明像素时回退资源色相，全为灰阶时保留低饱和灰调。 */
export function analyzeIconPixels(data: Uint8ClampedArray, fallbackHue: number): IconPalette {
  const binWeight = new Float64Array(HUE_BINS);
  const binCos = new Float64Array(HUE_BINS);
  const binSin = new Float64Array(HUE_BINS);
  const binSat = new Float64Array(HUE_BINS);

  let opaqueCount = 0;
  let chromaticCount = 0;
  let totalWeight = 0;

  for (let i = 0; i + 3 < data.length; i += 4) {
    const a = data[i + 3];
    if (a < ALPHA_MIN) continue;
    opaqueCount += 1;
    const { h, s, l, chroma } = rgbToHsl(data[i], data[i + 1], data[i + 2]);
    // 过暗描边、近白高光与极低彩度像素归为无彩度，避免噪点主导色相
    if (s < 14 || chroma < 0.08 || l < 7 || l > 95) continue;
    chromaticCount += 1;
    const midToneBias = 1 - 0.45 * Math.abs((2 * l) / 100 - 1);
    const weight = (a / 255) * (0.35 + 0.65 * (s / 100)) * midToneBias;
    const bin = Math.floor(h / BIN_DEG) % HUE_BINS;
    const rad = (h * Math.PI) / 180;
    binWeight[bin] += weight;
    binCos[bin] += Math.cos(rad) * weight;
    binSin[bin] += Math.sin(rad) * weight;
    binSat[bin] += s * weight;
    totalWeight += weight;
  }

  if (opaqueCount === 0) return fallbackIconPalette(fallbackHue);

  if (chromaticCount === 0 || totalWeight <= 0) {
    const baseHue = normalizeHue(fallbackHue);
    return {
      primary: { h: baseHue, s: 9 },
      secondary: { h: normalizeHue(baseHue + 28), s: 7 },
      grayscale: true,
    };
  }

  let primaryBin = 0;
  let bestPrimaryScore = -1;
  for (let b = 0; b < HUE_BINS; b++) {
    if (binWeight[b] <= 0) continue;
    const prev = (b + HUE_BINS - 1) % HUE_BINS;
    const next = (b + 1) % HUE_BINS;
    const score = binWeight[b] + 0.35 * (binWeight[prev] + binWeight[next]);
    if (score > bestPrimaryScore) {
      bestPrimaryScore = score;
      primaryBin = b;
    }
  }

  let cos1 = 0;
  let sin1 = 0;
  let sat1 = 0;
  let weight1 = 0;
  for (const offset of [-1, 0, 1]) {
    const b = (primaryBin + offset + HUE_BINS) % HUE_BINS;
    cos1 += binCos[b];
    sin1 += binSin[b];
    sat1 += binSat[b];
    weight1 += binWeight[b];
  }
  const h1 = normalizeHue((Math.atan2(sin1, cos1) * 180) / Math.PI);
  const s1 = clamp(sat1 / weight1, 14, 100);

  const binMeanHue = (b: number) => normalizeHue((Math.atan2(binSin[b], binCos[b]) * 180) / Math.PI);

  let secondaryBin = -1;
  let bestSecondaryScore = -1;
  for (let b = 0; b < HUE_BINS; b++) {
    if (binWeight[b] < totalWeight * 0.05) continue;
    const hb = binMeanHue(b);
    const dist = hueDistance(hb, h1);
    if (dist < 32) continue;
    const score = binWeight[b] * (0.6 + 0.4 * (dist / 180));
    if (score > bestSecondaryScore) {
      bestSecondaryScore = score;
      secondaryBin = b;
    }
  }

  let h2: number;
  let s2: number;
  if (secondaryBin >= 0) {
    let cos2 = 0;
    let sin2 = 0;
    let sat2 = 0;
    let weight2 = 0;
    for (const offset of [-1, 0, 1]) {
      const b = (secondaryBin + offset + HUE_BINS) % HUE_BINS;
      if (binWeight[b] <= 0) continue;
      if (offset !== 0 && hueDistance(binMeanHue(b), h1) < 24) continue;
      cos2 += binCos[b];
      sin2 += binSin[b];
      sat2 += binSat[b];
      weight2 += binWeight[b];
    }
    h2 = normalizeHue((Math.atan2(sin2, cos2) * 180) / Math.PI);
    s2 = clamp(sat2 / weight2, 14, 100);
  } else {
    h2 = normalizeHue(h1 + 28);
    s2 = clamp(s1 * 0.85, 16, 92);
  }

  return {
    primary: { h: h1, s: s1 },
    secondary: { h: h2, s: s2 },
    grayscale: false,
  };
}

/** 提取图标主副双色，给定 cacheKey 时命中内存缓存不重复读像素。 */
export function extractIconPalette(bitmap: CanvasImageSource, fallbackHue: number, cacheKey?: string | null): IconPalette {
  const key = cacheKey && cacheKey.length > 0 ? cacheKey : null;
  if (key !== null) {
    const cached = paletteCache.get(key);
    if (cached !== undefined) {
      paletteCache.delete(key);
      paletteCache.set(key, cached);
      return cached;
    }
  }

  const pixels = sampleIconPixels(bitmap);
  const palette = pixels === null ? fallbackIconPalette(fallbackHue) : analyzeIconPixels(pixels, fallbackHue);

  if (key !== null) {
    paletteCache.set(key, palette);
    if (paletteCache.size > PALETTE_CACHE_LIMIT) {
      const oldest = paletteCache.keys().next().value;
      if (oldest !== undefined) paletteCache.delete(oldest);
    }
  }
  return palette;
}

/** 将动态计算的色相、饱和度、明度与不透明度合成为 Canvas 2D 渐变色停字符串。 */
export function canvasHsl(h: number, s: number, l: number, alpha = 1): string {
  const hue = Math.round(normalizeHue(h));
  const sat = Math.round(clamp(s, 0, 100));
  const light = Math.round(clamp(l, 0, 100));
  const a = clamp(alpha, 0, 1);
  // sk-guard-allow T1: Canvas 渐变色停由图标采样色相与日夜明度区间实时合成，Canvas API 不解析 CSS 变量令牌
  return a >= 1 ? `hsl(${hue} ${sat}% ${light}%)` : `hsl(${hue} ${sat}% ${light}% / ${Number(a.toFixed(3))})`;
}

function backdropSaturation(rawS: number, grayscale: boolean, nightMode: boolean): number {
  if (grayscale) return nightMode ? clamp(Math.round(rawS * 0.6), 3, 8) : clamp(Math.round(rawS * 0.8), 4, 10);
  if (nightMode) return clamp(Math.round(14 + rawS * 0.18), 18, 30);
  return clamp(Math.round(24 + rawS * 0.3), 28, 54);
}

/**
 * 在目标画布上绘制图标派生的双色偏心柔光底纹与右侧局部放大轮廓肌理。
 * 日樱明度钳制在 [89%, 97%]，夜樱明度钳制在 [17%, 26%]，与 art 卡面共享明暗对比度区间。
 */
export function drawIconBackdrop(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  dpr: number,
  bitmap: CanvasImageSource,
  fallbackHue: number,
  nightMode: boolean,
  options?: IconBackdropOptions,
): IconPalette {
  const cw = Math.max(1, Math.round(width * dpr));
  const ch = Math.max(1, Math.round(height * dpr));
  const palette = extractIconPalette(bitmap, fallbackHue, options?.cacheKey);
  const s1 = backdropSaturation(palette.primary.s, palette.grayscale, nightMode);
  const s2 = backdropSaturation(palette.secondary.s, palette.grayscale, nightMode);
  const h1 = palette.primary.h;
  const h2 = palette.secondary.h;

  const canPaintGradients =
    typeof ctx.createLinearGradient === "function" &&
    typeof ctx.createRadialGradient === "function" &&
    typeof ctx.fillRect === "function";

  if (canPaintGradients) {
    // 1. 斜向线性底色：日樱 L ∈ [91%, 96%]，夜樱 L ∈ [18%, 22%]
    const base = ctx.createLinearGradient(0, 0, cw, ch);
    if (nightMode) {
      base.addColorStop(0, canvasHsl(h1, s1, 18));
      base.addColorStop(0.55, canvasHsl(h1, s1, 20));
      base.addColorStop(1, canvasHsl(h2, s2, 22));
    } else {
      base.addColorStop(0, canvasHsl(h1, s1, 96));
      base.addColorStop(0.55, canvasHsl(h1, Math.max(4, Math.round(s1 * 0.92)), 93));
      base.addColorStop(1, canvasHsl(h2, s2, 91));
    }
    ctx.fillStyle = base;
    ctx.fillRect(0, 0, cw, ch);

    // 2a. 左中偏心径向柔光：呼应左下 64×64 资源图标的落点
    const r1 = Math.max(cw, ch) * 0.62;
    const glow1 = ctx.createRadialGradient(cw * 0.18, ch * 0.74, 0, cw * 0.18, ch * 0.74, r1);
    const glowS1 = palette.grayscale ? s1 : clamp(s1 + (nightMode ? 4 : 4), 4, nightMode ? 32 : 56);
    if (nightMode) {
      glow1.addColorStop(0, canvasHsl(h1, glowS1, 25, 0.56));
      glow1.addColorStop(1, canvasHsl(h1, s1, 19, 0));
    } else {
      glow1.addColorStop(0, canvasHsl(h1, glowS1, 89, 0.54));
      glow1.addColorStop(1, canvasHsl(h1, s1, 95, 0));
    }
    ctx.fillStyle = glow1;
    ctx.fillRect(0, 0, cw, ch);

    // 2b. 右上偏中径向柔光：副色向右侧扩散，与主色形成柔和冷暖或明暗层次
    const r2 = Math.max(cw, ch) * 0.58;
    const glow2 = ctx.createRadialGradient(cw * 0.76, ch * 0.26, 0, cw * 0.76, ch * 0.26, r2);
    const glowS2 = palette.grayscale ? s2 : clamp(s2 + (nightMode ? 4 : 4), 4, nightMode ? 32 : 56);
    if (nightMode) {
      glow2.addColorStop(0, canvasHsl(h2, glowS2, 24, 0.5));
      glow2.addColorStop(1, canvasHsl(h2, s2, 19, 0));
    } else {
      glow2.addColorStop(0, canvasHsl(h2, glowS2, 90, 0.48));
      glow2.addColorStop(1, canvasHsl(h2, s2, 95, 0));
    }
    ctx.fillStyle = glow2;
    ctx.fillRect(0, 0, cw, ch);
  }

  // 3. 右侧局部放大像素轮廓肌理
  const dims = sourceDimensions(bitmap);
  if (dims !== null) {
    const natW = options?.naturalWidth ?? dims.width;
    const isPixelArt = natW <= 64;
    const targetEdge = Math.round(ch * 1.48);
    const scale = targetEdge / Math.max(dims.width, dims.height);
    const drawW = Math.max(1, Math.round(dims.width * scale));
    const drawH = Math.max(1, Math.round(dims.height * scale));
    // 中心落在宽度 62%–82% 之间，并避开左侧 14 + 64 = 78px 的前景图标区
    const preferredCx = Math.round(cw * 0.74);
    const minSafeCx = Math.round(82 * dpr + drawW * 0.36);
    const cx = cw > Math.round(140 * dpr) ? clamp(Math.max(preferredCx, minSafeCx), Math.round(cw * 0.62), Math.round(cw * 0.82)) : preferredCx;
    const cy = Math.round(ch * 0.54);
    const dx = Math.round(cx - drawW / 2);
    const dy = Math.round(cy - drawH / 2);
    const silhouetteAlpha = nightMode ? 0.17 : 0.13;

    const buffer = canPaintGradients ? createScratchCanvas(cw, ch) : null;
    const bufCtx = buffer?.ctx ?? null;
    if (buffer !== null && bufCtx !== null && typeof bufCtx.createLinearGradient === "function" && typeof bufCtx.fillRect === "function") {
      bufCtx.clearRect?.(0, 0, cw, ch);
      bufCtx.globalCompositeOperation = "source-over";
      bufCtx.globalAlpha = 1;
      bufCtx.imageSmoothingEnabled = !isPixelArt;
      if (!isPixelArt) bufCtx.imageSmoothingQuality = "high";
      bufCtx.drawImage(bitmap, 0, 0, dims.width, dims.height, dx, dy, drawW, drawH);

      // 水平渐隐遮罩：左缘完全融进底色，右缘轻微收敛以免干扰右上角胶囊阅读
      bufCtx.globalCompositeOperation = "destination-in";
      const mask = bufCtx.createLinearGradient(dx, 0, dx + drawW, 0);
      mask.addColorStop(0, canvasHsl(0, 0, 0, 0));
      mask.addColorStop(0.28, canvasHsl(0, 0, 0, 0.38));
      mask.addColorStop(0.64, canvasHsl(0, 0, 0, 1));
      mask.addColorStop(1, canvasHsl(0, 0, 0, 0.72));
      bufCtx.fillStyle = mask;
      bufCtx.fillRect(0, 0, cw, ch);

      ctx.save();
      ctx.globalAlpha = silhouetteAlpha;
      ctx.imageSmoothingEnabled = !isPixelArt;
      ctx.drawImage(buffer.canvas, 0, 0);
      ctx.restore();
    } else {
      ctx.save();
      ctx.globalAlpha = silhouetteAlpha;
      ctx.imageSmoothingEnabled = !isPixelArt;
      if (!isPixelArt) ctx.imageSmoothingQuality = "high";
      ctx.drawImage(bitmap, 0, 0, dims.width, dims.height, dx, dy, drawW, drawH);
      ctx.restore();
    }
  }

  return palette;
}

// ---------------------------------------------------------------- 明暗订阅

const nightListeners = new Set<() => void>();
let nightObserver: MutationObserver | null = null;

function readNightMode(): boolean {
  return typeof document !== "undefined" && document.documentElement.dataset.skMode === "night";
}

function subscribeNightMode(listener: () => void): () => void {
  if (typeof document === "undefined" || typeof MutationObserver === "undefined") return () => undefined;
  nightListeners.add(listener);
  if (nightObserver === null) {
    nightObserver = new MutationObserver(() => {
      for (const fn of nightListeners) fn();
    });
    nightObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-sk-mode"],
    });
  }
  return () => {
    nightListeners.delete(listener);
    if (nightListeners.size === 0 && nightObserver !== null) {
      nightObserver.disconnect();
      nightObserver = null;
    }
  };
}

/** 订阅 `:root[data-sk-mode="night"]`，多张卡面共用同一观察器并在明暗切换时触发重绘。 */
export function useNightMode(): boolean {
  return useSyncExternalStore(subscribeNightMode, readNightMode, () => false);
}
