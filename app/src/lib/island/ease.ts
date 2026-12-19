// 状态岛动效用的弹簧预设、缓动曲线、时长与两个小工具。时钟（clock.ts）与渲染器共用这一份。

import { SPRING_PARAMS } from "../motion";
import type { Bezier, SpringName, SpringParams } from "./types";

/** 与全局动效同一组弹簧：状态岛和别处的弹出、落位手感要一致。 */
export const SPRINGS: Readonly<Record<SpringName, SpringParams>> = SPRING_PARAMS;

/**
 * 补间曲线。注意命名：out 是「起手快、落点前收住」的入场曲线（等于全局的 fade.in），
 * in 是「起手慢」的退场曲线（等于全局的 fade.out）。
 */
export const EASE: Readonly<{ std: Bezier; out: Bezier; in: Bezier }> = {
  std: [0.2, 0.8, 0.2, 1],
  out: [0.16, 1, 0.3, 1],
  in: [0.4, 0, 1, 1],
};

/** 补间时长，毫秒。 */
export const DUR = { out: 120, hover: 150, in: 200, reveal: 300 } as const;

export const clamp = (x: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, x));
export const lerp = (a: number, b: number, t: number): number => a + (b - a) * t;

/** 三次贝塞尔缓动：ease 给定进度 x 求 y；slope 求 dy/dx，补间被弹簧接手时靠它算出当前速度。 */
export interface BezierCurve {
  ease(p: number): number;
  slope(p: number): number;
}

export function bezier(x1: number, y1: number, x2: number, y2: number): BezierCurve {
  for (const [name, n] of [["x1", x1], ["y1", y1], ["x2", x2], ["y2", y2]] as const) {
    if (!Number.isFinite(n)) throw new TypeError(`贝塞尔参数 ${name} 要是有限数：${n}`);
  }
  // x 不单调时一个 x 对应多个 y，曲线不成函数
  if (x1 < 0 || x1 > 1 || x2 < 0 || x2 > 1) throw new RangeError(`贝塞尔的 x1、x2 要在 0 到 1 之间：${x1}, ${x2}`);
  if (x1 === y1 && x2 === y2) return { ease: (p) => clamp(p, 0, 1), slope: () => 1 };

  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const sampleX = (s: number): number => ((ax * s + bx) * s + cx) * s;
  const sampleY = (s: number): number => ((ay * s + by) * s + cy) * s;
  const slopeX = (s: number): number => (3 * ax * s + 2 * bx) * s + cx;
  const slopeY = (s: number): number => (3 * ay * s + 2 * by) * s + cy;
  const EPS = 1e-10;

  function paramForX(x: number): number {
    let s = x;
    for (let i = 0; i < 8; i++) {
      const err = sampleX(s) - x;
      if (Math.abs(err) < EPS && s >= 0 && s <= 1) return s;
      const d = slopeX(s);
      if (Math.abs(d) < 1e-9) break;
      s -= err / d;
    }
    // 牛顿法在导数近零处不收敛时退回二分
    let lo = 0;
    let hi = 1;
    s = x;
    for (let i = 0; i < 64; i++) {
      const sx = sampleX(s);
      if (Math.abs(sx - x) < EPS) break;
      if (x > sx) lo = s;
      else hi = s;
      s = (lo + hi) / 2;
    }
    return s;
  }

  return {
    ease(p) {
      if (p <= 0) return 0;
      if (p >= 1) return 1;
      return sampleY(paramForX(p));
    },
    slope(p) {
      const s = paramForX(clamp(p, 0, 1));
      const dx = slopeX(s);
      if (dx !== 0) return slopeY(s) / dx;
      // 只在端点且 x1 = 0 或 x2 = 1 时 dx 为零：取紧挨端点处的斜率作极限
      const near = s < 0.5 ? 1e-6 : 1 - 1e-6;
      return slopeY(near) / slopeX(near);
    },
  };
}
