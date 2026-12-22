// 截图的画布：缩略图按 16:9 的框裁切铺满，大图在给定的框里完整显示。图经材质协议取来，解码成位图画进 Canvas
// （CSP 只放行本源的 <img>，见 ui/remote-image）。

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { coverRect, prepareDisplayCanvas, useDevicePixelRatio } from "../../art/illustrations/canvas";
import { Icon } from "../../art/Icon";
import { shotColumns } from "../../domain/screenshots";
import { cx } from "../../lib/util";
import { useNearViewport, useRemoteImage, type RemoteImageState } from "../../ui/remote-image";
import { Skeleton } from "../../ui/Skeleton";
import { shotBitmaps } from "./ShotFlight";
import styles from "./shots.module.css";

/** 后端缩略图的长边：照原样解码，格子再大再小都不重解，缩放只重画。 */
const THUMB_EDGE = 480;

/** 截图缩略图提前约 4 行进入预取范围，正常滚动时在进视口前即完成解码。 */
const SHOT_PRELOAD_MARGIN_PX = 640;

/**
 * 缩略图格子在预取范围里停够这么久才取。后端第一次取时现做缩略图、同时做的张数有限，截图很多时拖拽滚动条飞速掠过，
 * 途经的格子一进范围就取的话都排进了队，停下来的那几格要等前面的做完才出图。
 */
const THUMB_DWELL_MS = 120;

/** 本机已缓存的 JPEG 缩略图几毫秒即回，不闪扫光骨架；只有首次生成大图缩略图超过此时长才显出扫光并交叉淡入。 */
const SHIMMER_DELAY_MS = 180;

/** 把位图按 cover 裁切画满 width × height（CSS 像素）；bitmap 为 null 时这块画布不在，不画。 */
function useDrawCover(canvas: RefObject<HTMLCanvasElement | null>, bitmap: ImageBitmap | null, width: number, height: number, dpr: number): void {
  useLayoutEffect(() => {
    if (bitmap === null) return;
    const el = canvas.current;
    if (el === null) throw new Error("截图的 <canvas> 尚未挂载");
    const ctx = prepareDisplayCanvas(el, width, height, dpr, true);
    const r = coverRect(bitmap.width, bitmap.height, el.width, el.height);
    ctx.drawImage(bitmap, r.sx, r.sy, r.sw, r.sh, 0, 0, el.width, el.height);
    shotBitmaps.set(el, bitmap);
    return () => { shotBitmaps.delete(el); };
  }, [canvas, bitmap, width, height, dpr]);
}

const readyBitmap = (image: RemoteImageState): ImageBitmap | null => (image.status === "ready" ? image.bitmap : null);

/**
 * 按容器内宽排几列。挂载时在布局效应里先同步量一次，首帧就是终值，不会先按一列画一帧；之后随卡片宽度变化。
 */
export function useShotColumns(minTile: number, maxColumns: number): [RefObject<HTMLDivElement | null>, { columns: number; tileWidth: number }] {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) throw new Error("截图网格的容器尚未挂载");
    setWidth(el.clientWidth);
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) setWidth(entry.contentRect.width);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [ref, shotColumns(width, minTile, maxColumns)];
}

/**
 * 网格里的一张缩略图。在视口外扩 200 px 的范围里停够 THUMB_DWELL_MS 才开始取，在那之前只是静止的底色；
 * 取图期间光带横扫，图到了在光带上淡入，淡完再撤掉光带。滚出去卸载时没取完的请求随之中止。
 * 取不到时是底色上的图片图标，不显示裂图。
 */
export function ShotThumb({ url, width, height, className }: { url: string; width: number; height: number; className?: string }) {
  const ref = useRef<HTMLSpanElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const dpr = useDevicePixelRatio();
  const near = useNearViewport(ref, THUMB_DWELL_MS, SHOT_PRELOAD_MARGIN_PX);
  const image = useRemoteImage(url, near, THUMB_EDGE, "thumb", true);
  const [trackedUrl, setTrackedUrl] = useState(url);
  const [shimmerShown, setShimmerShown] = useState(false);
  const [revealed, setRevealed] = useState(false);
  if (trackedUrl !== url) {
    setTrackedUrl(url);
    setShimmerShown(false);
    setRevealed(false);
  }
  const waiting = near && image.status !== "ready" && image.status !== "failed";
  useEffect(() => {
    if (!waiting || shimmerShown) return;
    const timer = setTimeout(() => setShimmerShown(true), SHIMMER_DELAY_MS);
    return () => clearTimeout(timer);
  }, [waiting, shimmerShown]);

  useDrawCover(canvas, readyBitmap(image), width, height, dpr);
  const view = image.status === "failed" ? "fallback" : image.status === "ready" ? "image" : near ? "loading" : "pending";
  const showSkeleton = (view === "loading" && shimmerShown) || (view === "image" && shimmerShown && !revealed);

  return (
    <span ref={ref} className={cx(styles.thumb, className)} data-view={view} data-shot-thumb-url={url} aria-hidden="true">
      {showSkeleton && <Skeleton shape="block" width="100%" height="100%" radius="sm" className={styles.shimmer} />}
      {view === "image" &&
        (shimmerShown ? (
          <canvas ref={canvas} className={styles.canvas} onAnimationEnd={() => setRevealed(true)} />
        ) : (
          <canvas ref={canvas} className={styles.canvasStill} />
        ))}
      {view === "fallback" && <Icon name="image" size={24} />}
    </span>
  );
}

/**
 * 大图：在 box（CSS 像素）里按原图比例完整显示。先把已缓存的缩略图放大垫在下面，原图解码好再盖上去淡入，
 * 前后翻页时不先闪一下空白。原图取不到时显示 failed 给的说明。
 */
export function ShotFull({
  url,
  thumbUrl,
  size,
  box,
  failed,
  preview,
  onFrame,
}: {
  url: string;
  thumbUrl: string;
  /** 列表给的原图宽高；读不出时为 null，按取到的图算。 */
  size: { width: number; height: number } | null;
  box: { width: number; height: number };
  failed: string;
  preview?: HTMLCanvasElement;
  onFrame?(element: HTMLElement): void;
}) {
  const dpr = useDevicePixelRatio();
  // 解码上限按 512 一档取整：拖动窗口改尺寸时不每一像素都重新解一遍原图
  const edge = Math.ceil((Math.max(box.width, box.height) * dpr) / 512) * 512;
  const full = useRemoteImage(url, true, edge);
  const thumb = useRemoteImage(thumbUrl, true, THUMB_EDGE, "thumb", true);
  const natural = size ?? (full.status === "ready" ? { width: full.naturalWidth, height: full.naturalHeight } : thumb.status === "ready" ? { width: thumb.naturalWidth, height: thumb.naturalHeight } : preview ?? { width: 16, height: 9 });
  const scale = Math.min(box.width / natural.width, box.height / natural.height, 1);
  const width = Math.max(1, Math.round(natural.width * scale));
  const height = Math.max(1, Math.round(natural.height * scale));
  const fullCanvas = useRef<HTMLCanvasElement>(null);
  const thumbCanvas = useRef<HTMLCanvasElement>(null);
  const previewCanvas = useRef<HTMLCanvasElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const [revealed, setRevealed] = useState(false);
  const waiting = full.status !== "ready" && thumb.status !== "ready";
  const showPreview = preview !== undefined && thumb.status !== "ready" && !revealed && full.status !== "failed";
  useDrawCover(fullCanvas, readyBitmap(full), width, height, dpr);
  // 原图淡入完就撤掉垫底的缩略图画布，之后不再画它；原图取不到时整块换成说明，缩略图画布不在，同样不画
  useDrawCover(thumbCanvas, revealed || full.status === "failed" ? null : readyBitmap(thumb), width, height, dpr);
  useLayoutEffect(() => {
    if (!showPreview) return;
    const el = previewCanvas.current;
    if (el === null) throw new Error("截图的预览画布尚未挂载");
    const ctx = prepareDisplayCanvas(el, width, height, dpr, true);
    ctx.drawImage(preview, 0, 0, el.width, el.height);
  }, [dpr, height, preview, showPreview, width]);
  useLayoutEffect(() => {
    if (frame.current !== null) onFrame?.(frame.current);
  }, [height, onFrame, width]);

  if (full.status === "failed") {
    return (
      <div className={styles.fullFailed} role="img" aria-label={failed}>
        <Icon name="image" size={24} />
        <span>{failed}</span>
      </div>
    );
  }
  return (
    <div ref={frame} className={styles.full} style={{ width, height }} data-shot-full="" data-waiting={waiting || undefined}>
      {waiting && !showPreview && <Skeleton shape="block" width="100%" height="100%" radius="sm" className={styles.shimmer} />}
      {showPreview && <canvas ref={previewCanvas} className={styles.fullLayer} />}
      {thumb.status === "ready" && !revealed && <canvas ref={thumbCanvas} className={styles.fullLayer} />}
      {full.status === "ready" && <canvas ref={fullCanvas} className={cx(styles.fullLayer, styles.canvas)} onAnimationEnd={() => setRevealed(true)} />}
    </div>
  );
}
