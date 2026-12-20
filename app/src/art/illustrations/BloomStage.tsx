// 花期图形：按档取花枝素材里一段带枝的精灵单独成图，供日历格子与按天排开的一行使用。日樱是花枝的固定调色板（base 色调），
// 和账户页的花枝是同一套颜色；夜樱只把枝的木色换成素材里 sprigNight 那一套更亮的，花与花苞不变。强调色不影响颜色。

import { useMemo } from "react";
import { cx } from "../../lib/util";
import data from "../blossom-branch.json";
import { LruCache } from "../iso/render";
import { BitmapCanvas } from "./BitmapCanvas";
import { BRANCH_PALETTE, paintSprite, paletteWith, rasterizeBranch, type BranchArt, type SpriteName } from "./branch-art";
import styles from "./BloomStage.module.css";
import { pixelsToCanvas, useDevicePixelRatio } from "./canvas";
import type { Rgb } from "./color";

export type BloomLevel = 1 | 2 | 3 | 4;

/** 画出来的明暗，即 <html> 上 data-sk-mode 的取值。美术件不读外观状态，由上层按外观传入。 */
export type BloomMode = "day" | "night";

export interface BloomStageProps {
  level: BloomLevel;
  mode: BloomMode;
  /** 一个像素格在 CSS 像素里的边长，默认 2。 */
  cell?: number;
  className?: string;
}

/**
 * 两种明暗各用的调色板。夜樱的日格底比日樱暗得多，原木色的枝落在上面几乎看不见，夜樱这一套只把木色提亮，
 * 花与花苞的颜色两边相同，枝不抢花。别处的花枝插画仍用固定调色板，不跟着换。
 */
const PALETTES: ReadonlyMap<BloomMode, readonly Rgb[]> = new Map([
  ["day", BRANCH_PALETTE],
  ["night", paletteWith(data.sprigNight)],
]);

function paletteOf(mode: BloomMode): readonly Rgb[] {
  const palette = PALETTES.get(mode);
  if (palette === undefined) throw new Error(`花期图形只有日樱、夜樱两种明暗，收到 ${String(mode)}`);
  return palette;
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
 * 栅格化好的位图按 明暗 | 档 | 每格设备像素 共用：一个月历同时挂四十来朵，同一档只画一次。位图只取决于这三样，dpr 只影响贴上去的
 * CSS 尺寸，所以缩放比不同而每格设备像素相同时也共用。两种明暗乘四档乘几种格宽、再算上窗口拖到另一块屏幕后的一套，到不了上限；
 * 超出时丢最久没用的一张，还挂着的图形照样拿着它，交给垃圾回收。
 */
const BLOOM_CACHE_LIMIT = 32;
const rasterized = new LruCache<string, OffscreenCanvas>(BLOOM_CACHE_LIMIT);

function bloomBitmap(level: BloomLevel, cellDevice: number, mode: BloomMode): OffscreenCanvas {
  const key = `${mode}|${level}|${cellDevice}`;
  const hit = rasterized.get(key);
  if (hit !== undefined) return hit;
  const made = pixelsToCanvas(rasterizeBranch(levelArt(level), cellDevice, paletteOf(mode)));
  rasterized.set(key, made);
  return made;
}

/**
 * 花期图形，纯装饰。外框正好是 bloomSize 的尺寸；画布只占整格覆盖到的部分，在外框里居中，余量按整设备像素分配，
 * 外框落在设备像素网格上时画布也落在网格上，位图一比一贴上，不再被浏览器缩放。
 * 换明暗时取另一张位图，BitmapCanvas 在这次提交的布局阶段重贴，画布节点不换。
 */
export function BloomStage({ level, mode, cell = DEFAULT_CELL, className }: BloomStageProps) {
  const { width, height } = bloomSize(level, cell);
  const { cols, rows } = levelArt(level);
  const dpr = useDevicePixelRatio();
  const cellDevice = deviceCell(cell, dpr);
  const bitmap = useMemo(() => bloomBitmap(level, cellDevice, mode), [level, cellDevice, mode]);
  const insetX = Math.max(0, Math.floor((width * dpr - cols * cellDevice) / 2)) / dpr;
  const insetY = Math.max(0, Math.floor((height * dpr - rows * cellDevice) / 2)) / dpr;
  return (
    <span className={cx(styles.stage, className)} style={{ width, height, paddingLeft: insetX, paddingTop: insetY }} aria-hidden="true" data-level={level} data-mode={mode}>
      <BitmapCanvas bitmap={bitmap} cssWidth={(cols * cellDevice) / dpr} cssHeight={(rows * cellDevice) / dpr} dpr={dpr} className={styles.art} />
    </span>
  );
}
