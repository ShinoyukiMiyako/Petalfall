// 轮廓路径：整座岛是一条逐帧算出的 SVG 路径，两枚胶囊加中间的液桥。

import { H, R, n } from "./constants";
import type { OutlineKick, OutlineMotion } from "./types";

/** 补全缺省值之后的形变参数。 */
export type ResolvedMotion = Required<OutlineMotion>;

/** 这一帧的轮廓是一整枚（whole）、带桥（neck）还是两枚（apart）；调用方据此判断断开与吸回的那一刻。 */
export type IslandShape = "whole" | "neck" | "apart";

export interface IslandOutlinePath {
  readonly d: string;
  readonly shape: IslandShape;
}

/** 圆角矩形的闭合路径，从左上圆角的右端起顺时针一圈。 */
export function roundRect(x0: number, x1: number, top: number, h: number, rad: number): string {
  const r = Math.max(0, Math.min(rad, (x1 - x0) / 2, h / 2));
  const b = top + h;
  return (
    `M${n(x0 + r)} ${n(top)}H${n(x1 - r)}A${n(r)} ${n(r)} 0 0 1 ${n(x1)} ${n(top + r)}V${n(b - r)}A${n(r)} ${n(r)} 0 0 1 ${n(x1 - r)} ${n(b)}` +
    `H${n(x0 + r)}A${n(r)} ${n(r)} 0 0 1 ${n(x0)} ${n(b - r)}V${n(top + r)}A${n(r)} ${n(r)} 0 0 1 ${n(x0 + r)} ${n(top)}Z`
  );
}

/**
 * 整座岛的轮廓：主岛 [a0, a1] 与副岛 [b0, b1] 两枚等高胶囊的并集。
 * 看的是主岛右端的圆头与副岛左端的圆头：圆心重合或交错时并集就是一枚更长的胶囊；圆心拉开后两个圆头之间出现缺口，
 * 缺口两侧各用一段半径 rho 的凹弧与两个圆头相切，就是液桥。两个圆头分开以后桥还连着，rho 随缝宽收小，
 * 收到桥的腰细到零时断开，剩下两枚各自完整的胶囊。
 * mo 是材质的形变参数；drift 是断开后副岛轮廓的横向回弹，只挪已经断开的那枚胶囊，
 * 断没断仍按不带回弹的缝宽算，回摆时不会重新搭上桥。
 */
export function islandPath(
  a0: number,
  a1: number,
  b0: number,
  b1: number,
  gap: number,
  mo: ResolvedMotion,
  drift = 0,
): IslandOutlinePath {
  a1 = Math.max(a1, a0 + H);
  b1 = Math.max(b1, b0 + H);
  const xa = a1 - R;
  const xb = b0 + R;
  const e = (xb - xa) / 2;
  if (e <= 0.02) return { d: roundRect(a0, Math.max(a1, b1), -R, H, R), shape: "whole" };
  const g = b0 - a1;
  const breakAt = Math.max(4, gap + mo.neckReach);
  const rho = g <= 0 ? mo.rho : mo.rho * Math.pow(Math.max(0, 1 - g / breakAt), mo.neckPow);
  const head = `M${n(a0 + R)} ${-R}H${n(xa)}`;
  const rightCap = `H${n(b1 - R)}A${R} ${R} 0 0 1 ${n(b1)} 0A${R} ${R} 0 0 1 ${n(b1 - R)} ${R}H${n(xb)}`;
  const leftCap = `H${n(a0 + R)}A${R} ${R} 0 0 1 ${n(a0)} 0A${R} ${R} 0 0 1 ${n(a0 + R)} ${-R}Z`;
  // 桥的腰还有厚度的条件：凹弧圆心到轴线的距离大于 rho
  if (rho > 0.05 && R * R + 2 * R * rho - e * e > 0.01) {
    const yf = Math.sqrt((R + rho) * (R + rho) - e * e);
    const tx = (R * e) / (R + rho);
    const ty = (R * yf) / (R + rho);
    return {
      d:
        head +
        `A${R} ${R} 0 0 1 ${n(xa + tx)} ${n(-ty)}A${n(rho)} ${n(rho)} 0 0 0 ${n(xb - tx)} ${n(-ty)}A${R} ${R} 0 0 1 ${n(xb)} ${-R}` +
        rightCap +
        `A${R} ${R} 0 0 1 ${n(xb - tx)} ${n(ty)}A${n(rho)} ${n(rho)} 0 0 0 ${n(xa + tx)} ${n(ty)}A${R} ${R} 0 0 1 ${n(xa)} ${R}` +
        leftCap,
      shape: "neck",
    };
  }
  if (e < R) {
    const m = (xa + xb) / 2;
    const yc = Math.sqrt(R * R - e * e);
    return {
      d:
        head +
        `A${R} ${R} 0 0 1 ${n(m)} ${n(-yc)}A${R} ${R} 0 0 1 ${n(xb)} ${-R}` +
        rightCap +
        `A${R} ${R} 0 0 1 ${n(m)} ${n(yc)}A${R} ${R} 0 0 1 ${n(xa)} ${R}` +
        leftCap,
      shape: "neck",
    };
  }
  return { d: roundRect(a0, a1, -R, H, R) + roundRect(b0 + drift, b1 + drift, -R, H, R), shape: "apart" };
}

/**
 * 让 kick 出去的回弹第一下正好冲到 peak 像素，返回所需初速（像素每秒）。
 * 从静止被踢一脚的欠阻尼弹簧，峰值是 v/ω·exp(−ζ/√(1−ζ²)·atan(√(1−ζ²)/ζ))；bounce 为 0 时无解，由材质校验挡在外面。
 */
export function kickFor(spec: OutlineKick): number {
  const w = (2 * Math.PI) / spec.duration;
  const z = 1 - spec.bounce;
  const s = Math.sqrt(1 - z * z);
  return spec.peak * w * Math.exp((z / s) * Math.atan2(s, z));
}
