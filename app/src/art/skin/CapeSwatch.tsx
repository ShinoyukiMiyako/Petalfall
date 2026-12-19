// 披风正面小图：从 64 × 32 的披风图裁出外侧正面（左上角起 (1, 1)、10 × 16 像素），按整数倍最近邻放大。
// 远程披风按缓存键经材质协议的 /cape/ 取，本机选的草稿按草稿键经 /draft/ 取。
// 取到之前、取不到、或图不是 64 × 32 时画同尺寸的中性占位块，取到后交叉淡化换上，没有布局位移。

import { useMemo } from "react";
import { capeUrl, draftSkinUrl } from "../../mc/art";
import { useArt } from "../../mc/useArt";
import { ArtCrossfade } from "../illustrations/ArtCrossfade";
import { BitmapCanvas } from "../illustrations/BitmapCanvas";
import { context2d, offscreen, useDevicePixelRatio } from "../illustrations/canvas";
import { capeFormat } from "./layout";

export type CapeSwatchSource = { kind: "cape"; sha1: string } | { kind: "draft"; key: string };

export interface CapeSwatchProps {
  source: CapeSwatchSource;
  /** 每个披风像素放大成几个 CSS px：3 为 30 × 48，4 为 40 × 64。 */
  scale: 3 | 4;
  /** 单独出现（旁边没有披风名）时的可访问名称；不传则 aria-hidden。 */
  label?: string;
}

/** 披风图上外侧正面的位置（游戏里从背后看到的那一面）。 */
const CAPE_FRONT = { x: 1, y: 1, w: 10, h: 16 } as const;

const warnedSizes = new Set<string>();

/** 按位图缓存放大后的正面：列表里同一件披风出现在几处、弹窗重开时都不重画。 */
const renders = new WeakMap<ImageBitmap, Map<string, OffscreenCanvas>>();

function frontCanvas(bitmap: ImageBitmap, scale: number, dpr: number): OffscreenCanvas {
  const key = `${scale}|${dpr}`;
  let cache = renders.get(bitmap);
  if (cache === undefined) {
    cache = new Map();
    renders.set(bitmap, cache);
  }
  const hit = cache.get(key);
  if (hit !== undefined) return hit;
  const canvas = offscreen(Math.round(CAPE_FRONT.w * scale * dpr), Math.round(CAPE_FRONT.h * scale * dpr));
  const ctx = context2d(canvas);
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(bitmap, CAPE_FRONT.x, CAPE_FRONT.y, CAPE_FRONT.w, CAPE_FRONT.h, 0, 0, canvas.width, canvas.height);
  cache.set(key, canvas);
  return canvas;
}

function sourceUrl(source: CapeSwatchSource): string {
  return source.kind === "cape" ? capeUrl(source.sha1) : draftSkinUrl(source.key);
}

export function CapeSwatch({ source, scale, label }: CapeSwatchProps) {
  const dpr = useDevicePixelRatio();
  const url = sourceUrl(source);
  const art = useArt(url);
  const bitmap = art.kind === "ready" ? art.bitmap : null;
  // 高清披风与 22 × 17 的旧披风不画，与立绘同一口径
  const usable = bitmap !== null && capeFormat(bitmap.width, bitmap.height);
  if (bitmap !== null && !usable && !warnedSizes.has(url)) {
    warnedSizes.add(url);
    console.warn(`[art] 披风尺寸 ${bitmap.width}x${bitmap.height} 不是 64x32，显示占位块：${url}`);
  }
  const width = CAPE_FRONT.w * scale;
  const height = CAPE_FRONT.h * scale;
  const front = useMemo(() => (bitmap === null || !usable ? null : frontCanvas(bitmap, scale, dpr)), [bitmap, usable, scale, dpr]);
  return (
    <span
      style={{ position: "relative", display: "inline-block", flex: "none", width, height }}
      data-sk-art="cape"
      data-art={front === null ? "placeholder" : "cape"}
      role={label === undefined ? undefined : "img"}
      aria-label={label}
      aria-hidden={label === undefined ? true : undefined}
    >
      <ArtCrossfade
        fallback={<span style={{ display: "block", width, height, borderRadius: "var(--sk-r-xs)", background: "var(--sk-bg-3)" }} />}
        real={front === null ? null : <BitmapCanvas bitmap={front} cssWidth={width} cssHeight={height} dpr={dpr} />}
        realKey={url}
      />
    </span>
  );
}
