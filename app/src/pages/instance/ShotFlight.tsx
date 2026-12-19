import { animate, motion, useMotionValue, useTransform } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { context2d } from "../../art/illustrations/canvas";
import { fade, springs } from "../../lib/motion";
import { usePaintedOnce } from "../../lib/usePaintedOnce";
import styles from "./shots.module.css";

export type ShotOrigin = { url: string; from: DOMRect; picture: HTMLCanvasElement; thumb: HTMLElement };
export type ShotFlightData = {
  kind: "open" | "back" | "close";
  url: string;
  from: DOMRect;
  to: DOMRect;
  picture: HTMLCanvasElement;
  hidden: HTMLElement[];
};

// 画布里的缩略图已裁切，飞行时需要位图的完整内容。只在发生切换时复制，虚拟网格卸载后也能继续用。
export const shotBitmaps = new WeakMap<HTMLCanvasElement, ImageBitmap>();

export function takeShotPicture(element: HTMLElement): HTMLCanvasElement | null {
  const canvases = [...element.querySelectorAll("canvas")].reverse();
  const canvas = canvases.find((candidate) => shotBitmaps.has(candidate));
  const bitmap = canvas === undefined ? undefined : shotBitmaps.get(canvas);
  if (bitmap === undefined) return null;
  const picture = document.createElement("canvas");
  picture.width = bitmap.width;
  picture.height = bitmap.height;
  context2d(picture).drawImage(bitmap, 0, 0);
  return picture;
}

export function shotRect(element: Element): DOMRect | null {
  if (!element.isConnected) return null;
  const rect = element.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0 ? rect : null;
}

/** 缩略图只在整张可见时做落点，虚拟列表预渲染的行与被滚动区域裁掉的格子都不算。 */
export function visibleShotRect(element: HTMLElement): DOMRect | null {
  const rect = shotRect(element);
  if (rect === null || rect.left < 0 || rect.top < 0 || rect.right > window.innerWidth || rect.bottom > window.innerHeight) return null;
  for (let ancestor = element.parentElement; ancestor !== null; ancestor = ancestor.parentElement) {
    const { overflowX, overflowY } = getComputedStyle(ancestor);
    const clipsX = overflowX !== "" && overflowX !== "visible";
    const clipsY = overflowY !== "" && overflowY !== "visible";
    if (!clipsX && !clipsY) continue;
    const bounds = ancestor.getBoundingClientRect();
    if (clipsX && (rect.left < bounds.left || rect.right > bounds.right)) return null;
    if (clipsY && (rect.top < bounds.top || rect.bottom > bounds.bottom)) return null;
  }
  return rect;
}

export function shotThumb(root: HTMLElement | null, url: string): HTMLElement | null {
  if (root === null) return null;
  return [...root.querySelectorAll<HTMLElement>('[data-shot-thumb-url][data-view="image"]')].find((el) => el.dataset.shotThumbUrl === url) ?? null;
}

export function captureShotOrigin(button: HTMLButtonElement, url: string): ShotOrigin | null {
  const thumb = shotThumb(button, url);
  if (thumb === null) return null;
  const from = visibleShotRect(thumb);
  const picture = from === null ? null : takeShotPicture(thumb);
  return from !== null && picture !== null ? { url, from, picture, thumb } : null;
}

export function ShotFlight({ data, frameRef, onDone }: { data: ShotFlightData; frameRef: RefObject<HTMLDivElement | null>; onDone(): void }) {
  const { from, to, picture, hidden, kind } = data;
  const content = useRef<HTMLDivElement>(null);
  const progress = useMotionValue(0);
  const opacity = useMotionValue(1);
  const painted = usePaintedOnce("shot", true);
  const x = useTransform(progress, [0, 1], [from.left - to.left, 0]);
  const y = useTransform(progress, [0, 1], [from.top - to.top, 0]);
  const scaleX = useTransform(progress, [0, 1], [from.width / to.width, 1]);
  const scaleY = useTransform(progress, [0, 1], [from.height / to.height, 1]);
  // 外框改变裁切范围，内层抵消外框的非等比缩放，竖图和宽幅图都不会被拉伸。
  const cover = useTransform(() => Math.max((to.width * scaleX.get()) / picture.width, (to.height * scaleY.get()) / picture.height));
  const pictureX = useTransform(() => cover.get() / scaleX.get());
  const pictureY = useTransform(() => cover.get() / scaleY.get());

  useLayoutEffect(() => {
    const node = content.current;
    if (node === null) throw new Error("截图过渡的画布容器尚未挂载");
    node.append(picture);
    for (const el of hidden) el.setAttribute("data-shot-in-flight", "");
    return () => {
      picture.remove();
      for (const el of hidden) el.removeAttribute("data-shot-in-flight");
    };
  }, [hidden, picture]);

  useEffect(() => {
    if (!painted) return;
    let dissolve: ReturnType<typeof animate> | undefined;
    const move = animate(progress, 1, {
      ...springs.tap,
      onComplete: () => {
        if (kind !== "open") {
          for (const el of hidden) el.removeAttribute("data-shot-in-flight");
          dissolve = animate(opacity, 0, { ...fade.out, onComplete: onDone });
        } else onDone();
      },
    });
    return () => {
      move.stop();
      dissolve?.stop();
    };
  }, [hidden, kind, onDone, opacity, painted, progress]);

  useEffect(() => {
    window.addEventListener("resize", onDone);
    return () => window.removeEventListener("resize", onDone);
  }, [onDone]);

  return (
    <motion.div
      ref={frameRef}
      className={styles.flight}
      aria-hidden="true"
      inert
      data-shot-flight=""
      style={{ top: to.top, left: to.left, width: to.width, height: to.height, x, y, scaleX, scaleY, opacity }}
    >
      <motion.div ref={content} className={styles.flightPicture} style={{ x: "-50%", y: "-50%", scaleX: pictureX, scaleY: pictureY }} />
    </motion.div>
  );
}
