// 花期图形：按档取花枝素材里一段带枝的精灵单独成图，供日历格子与按天排开的一行使用。颜色是花枝的固定调色板（base 色调），
// 日夜与强调色都不换，和账户页的花枝是同一套颜色。

import { useMemo } from "react";
import { cx } from "../../lib/util";
import { LruCache } from "../iso/render";
import { BitmapCanvas } from "./BitmapCanvas";
import { paintSprite, rasterizeBranch, type BranchArt, type SpriteName } from "./branch-art";
import styles from "./BloomStage.module.css";
import { pixelsToCanvas, useDevicePixelRatio } from "./canvas";

export type BloomLevel = 1 | 2 | 3 | 4;

export interface BloomStageProps {
  level: BloomLevel;
  /** 一个像素格在 CSS 像素里的边长，默认 2。 */
  cell?: number;
  className?: string;
}

const DEFAULT_CELL = 2;

/**
 * 同一段斜枝，枝上先是花苞，再开一朵、两朵、三朵：单朵花拎出来认不出是樱花，带上枝才认得出。
 * 四档都是 9 × 10 格，盒子一样大，档位只看开了几朵，日历里同一列的枝也对得齐。
 */
const LEVEL_SPRITES: readonly (readonly [BloomLevel, SpriteName])[] = [
  [1, "sprigStage1"],
  [2, "sprigStage2"],
  [3, "sprigStage3"],
  [4, "sprigStage4"],
];

// 四档的格值在模块加载时各展开一次：bloomSize 会在布局计算里被反复调用
const LEVEL_ART: ReadonlyMap<BloomLevel, BranchArt> = new Map(LEVEL_SPRITES.map(([level, sprite]) => [level, paintSprite(sprite, "base", false)]));

function levelArt(level: BloomLevel): BranchArt {
  const art = LEVEL_ART.get(level);
  if (art === undefined) throw new Error(`花期图形只有 1 到 4 档，收到 ${String(level)}`);
  return art;
}

function checkCell(cell: number): void {
  if (!(cell > 0 && Number.isFinite(cell))) throw new Error(`花期图形的格宽必须为有限正数：${cell}`);
}

/** 图形占的盒子（CSS px）：精灵格数乘格宽，与渲染出的外框一致，日历与按天的一行据此留位。 */
export function bloomSize(level: BloomLevel, cell: number = DEFAULT_CELL): { width: number; height: number } {
  checkCell(cell);
  const { cols, rows } = levelArt(level);
  return { width: cols * cell, height: rows * cell };
}

/**
 * 每格占几个设备像素：取不超过 cell × dpr 的最大整数。像素画只有整数倍才不糊；不四舍五入，因为 125% 下 2 CSS px 一格是
 * 2.5 个设备像素，入到 3 会比盒子大两成，压到日历的邻格上。不足一个设备像素时仍按 1 画，与花枝的取整一致。
 */
function deviceCell(cell: number, dpr: number): number {
  if (!(dpr > 0)) throw new Error(`设备像素比必须为正：${dpr}`);
  // 缩放比乘格宽本应得整数时，浮点结果可能差一丝，直接向下取整会少一个设备像素
  return Math.max(1, Math.floor(cell * dpr + 1e-6));
}

/**
 * 栅格化好的位图按 档 | 每格设备像素 共用：一个月历同时挂四十来朵，同一档只画一次。位图只取决于这两样，dpr 只影响贴上去的
 * CSS 尺寸，所以缩放比不同而每格设备像素相同时也共用。四档乘上几种格宽、再算上窗口拖到另一块屏幕后的一套，到不了上限；
 * 超出时丢最久没用的一张，还挂着的图形照样拿着它，交给垃圾回收。
 */
const BLOOM_CACHE_LIMIT = 16;
const rasterized = new LruCache<string, OffscreenCanvas>(BLOOM_CACHE_LIMIT);

function bloomBitmap(level: BloomLevel, cellDevice: number): OffscreenCanvas {
  const key = `${level}|${cellDevice}`;
  const hit = rasterized.get(key);
  if (hit !== undefined) return hit;
  const made = pixelsToCanvas(rasterizeBranch(levelArt(level), cellDevice));
  rasterized.set(key, made);
  return made;
}

/**
 * 花期图形，纯装饰。外框正好是 bloomSize 的尺寸；画布只占整格覆盖到的部分，在外框里居中，余量按整设备像素分配，
 * 外框落在设备像素网格上时画布也落在网格上，位图一比一贴上，不再被浏览器缩放。
 */
export function BloomStage({ level, cell = DEFAULT_CELL, className }: BloomStageProps) {
  const { width, height } = bloomSize(level, cell);
  const { cols, rows } = levelArt(level);
  const dpr = useDevicePixelRatio();
  const cellDevice = deviceCell(cell, dpr);
  const bitmap = useMemo(() => bloomBitmap(level, cellDevice), [level, cellDevice]);
  const insetX = Math.max(0, Math.floor((width * dpr - cols * cellDevice) / 2)) / dpr;
  const insetY = Math.max(0, Math.floor((height * dpr - rows * cellDevice) / 2)) / dpr;
  return (
    <span className={cx(styles.stage, className)} style={{ width, height, paddingLeft: insetX, paddingTop: insetY }} aria-hidden="true" data-level={level}>
      <BitmapCanvas bitmap={bitmap} cssWidth={(cols * cellDevice) / dpr} cssHeight={(rows * cellDevice) / dpr} dpr={dpr} className={styles.art} />
    </span>
  );
}
