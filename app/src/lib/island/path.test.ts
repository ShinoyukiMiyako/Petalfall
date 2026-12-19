import { describe, expect, it } from "vitest";
import { islandPath, kickFor, roundRect } from "./path";

// 岛高 34、圆头半径 17；默认的形变参数是 rho 10、neckReach −1、neckPow 1，停稳缝宽 8。
// 期望的路径串与断开点都由移植前的原函数逐字算出，这里钉住的是同一套几何与同一种数字格式。
const R = 17;
const H = 34;
const GAP = 8;
const motion = (over: { rho?: number; neckReach?: number; neckPow?: number } = {}) => {
  const mo = { rho: 10, neckReach: -1, neckPow: 1, drop: null, bulge: null, ...over };
  return mo;
};
const DEF = motion();

const capsule = (x0: number, x1: number) => roundRect(x0, x1, -R, H, R);

// 主岛固定在 [0, 100]，副岛宽 60、外缘离主岛右端 g 像素
const pair = (g: number, mo = DEF, gap = GAP, drift = 0) => islandPath(0, 100, 100 + g, 160 + g, gap, mo, drift);

/** 从带桥的路径里读出上沿那段凹弧，算桥腰到轴线的半厚：凹弧圆心离轴线比弧端点远 √(ρ² − 半弦²)，腰在圆心正下方 ρ 处。 */
function waist(d: string): number {
  const m = /A17 17 0 0 1 (-?[\d.]+) (-?[\d.]+)A([\d.]+) [\d.]+ 0 0 0 (-?[\d.]+) -?[\d.]+/.exec(d);
  if (m === null) throw new Error(`路径里没有凹弧：${d}`);
  const x1 = Number(m[1]);
  const y1 = Number(m[2]);
  const rho = Number(m[3]);
  const x2 = Number(m[4]);
  const half = (x2 - x1) / 2;
  return -y1 + Math.sqrt(rho * rho - half * half) - rho;
}

describe("roundRect", () => {
  it("宽度够时四角是半径 17 的圆弧，上下沿是直线", () => {
    expect(roundRect(0, 100, -17, 34, 17)).toBe(
      "M17.00 -17.00H83.00A17.00 17.00 0 0 1 100.00 0.00V0.00A17.00 17.00 0 0 1 83.00 17.00H17.00A17.00 17.00 0 0 1 0.00 0.00V0.00A17.00 17.00 0 0 1 17.00 -17.00Z",
    );
  });

  it("宽度小于直径时圆角收到半宽，上下沿直线退化成零长", () => {
    expect(roundRect(0, 20, -17, 34, 17)).toBe(
      "M10.00 -17.00H10.00A10.00 10.00 0 0 1 20.00 -7.00V7.00A10.00 10.00 0 0 1 10.00 17.00H10.00A10.00 10.00 0 0 1 0.00 7.00V-7.00A10.00 10.00 0 0 1 10.00 -17.00Z",
    );
  });

  it("宽度为零时圆角为零，只剩一条竖线", () => {
    expect(roundRect(5, 5, -17, 34, 17)).toBe(
      "M5.00 -17.00H5.00A0.00 0.00 0 0 1 5.00 -17.00V17.00A0.00 0.00 0 0 1 5.00 17.00H5.00A0.00 0.00 0 0 1 5.00 17.00V-17.00A0.00 0.00 0 0 1 5.00 -17.00Z",
    );
  });

  it("给的半径大于半高时按半高画", () => {
    expect(roundRect(0, 100, -17, 34, 40)).toBe(roundRect(0, 100, -17, 34, 17));
  });
});

describe("islandPath：并拢", () => {
  it("两枚交叠时是从主岛左端到副岛右端的一整枚胶囊", () => {
    const p = islandPath(0, 100, 60, 140, GAP, DEF);
    expect(p.shape).toBe("whole");
    expect(p.d).toBe(capsule(0, 140));
    expect(p.d).toBe(
      "M17.00 -17.00H123.00A17.00 17.00 0 0 1 140.00 0.00V0.00A17.00 17.00 0 0 1 123.00 17.00H17.00A17.00 17.00 0 0 1 0.00 0.00V0.00A17.00 17.00 0 0 1 17.00 -17.00Z",
    );
  });

  it("两个圆头的圆心正好重合时仍是一整枚", () => {
    // 主岛右圆心 83、副岛左圆心 66 + 17 = 83
    const p = islandPath(0, 100, 66, 140, GAP, DEF);
    expect(p.shape).toBe("whole");
    expect(p.d).toBe(capsule(0, 140));
  });

  it("不足一个岛高的区间按一个岛高算", () => {
    const p = islandPath(0, 10, 0, 20, GAP, DEF);
    expect(p.shape).toBe("whole");
    expect(p.d).toBe(capsule(0, 34));
  });
});

describe("islandPath：细颈", () => {
  it("缝宽 2 时上下沿各有一段半径 7.14 的内凹弧（sweep 为 0），桥腰半厚约 8.95", () => {
    const p = islandPath(0, 100, 102, 160, GAP, DEF);
    expect(p.shape).toBe("neck");
    expect(p.d).toBe(
      "M17.00 -17H83.00A17 17 0 0 1 95.67 -11.33A7.14 7.14 0 0 0 106.33 -11.33A17 17 0 0 1 119.00 -17H143.00A17 17 0 0 1 160.00 0A17 17 0 0 1 143.00 17H119.00A17 17 0 0 1 106.33 11.33A7.14 7.14 0 0 0 95.67 11.33A17 17 0 0 1 83.00 17H17.00A17 17 0 0 1 0.00 0A17 17 0 0 1 17.00 -17Z",
    );
    expect(p.d.match(/ 0 0 0 /g)).toHaveLength(2);
    // ρ = 10·(1 − 2/7)，e = 18，腰 = √((17 + ρ)² − e²) − ρ
    expect(waist(p.d)).toBeCloseTo(8.95, 1);
  });

  it("两个圆头已交错但圆心拉开时用满半径 rho 的凹弧", () => {
    const p = islandPath(0, 100, 90, 160, GAP, DEF);
    expect(p.shape).toBe("neck");
    expect(p.d).toBe(
      "M17.00 -17H83.00A17 17 0 0 1 90.56 -15.23A10.00 10.00 0 0 0 99.44 -15.23A17 17 0 0 1 107.00 -17H143.00A17 17 0 0 1 160.00 0A17 17 0 0 1 143.00 17H107.00A17 17 0 0 1 99.44 15.23A10.00 10.00 0 0 0 90.56 15.23A17 17 0 0 1 83.00 17H17.00A17 17 0 0 1 0.00 0A17 17 0 0 1 17.00 -17Z",
    );
  });

  it("rho 为 0 时没有凹弧，两个圆头直接交成尖腰", () => {
    const p = islandPath(0, 100, 90, 160, GAP, motion({ rho: 0 }));
    expect(p.shape).toBe("neck");
    expect(p.d).toBe(
      "M17.00 -17H83.00A17 17 0 0 1 95.00 -12.04A17 17 0 0 1 107.00 -17H143.00A17 17 0 0 1 160.00 0A17 17 0 0 1 143.00 17H107.00A17 17 0 0 1 95.00 12.04A17 17 0 0 1 83.00 17H17.00A17 17 0 0 1 0.00 0A17 17 0 0 1 17.00 -17Z",
    );
    expect(p.d).not.toMatch(/ 0 0 0 /);
  });

  it("缝宽越大桥腰越细", () => {
    const widths = [0.5, 1.5, 2.5, 3.5, 4.5].map((g) => {
      const p = pair(g);
      expect(p.shape).toBe("neck");
      return waist(p.d);
    });
    for (let i = 1; i < widths.length; i++) expect(widths[i]).toBeLessThan(widths[i - 1]);
    expect(widths[0]).toBeGreaterThan(widths[widths.length - 1] + 5);
  });
});

describe("islandPath：断开", () => {
  it("缝宽超过断开点后是两枚互不相连的圆角矩形", () => {
    const p = pair(8);
    expect(p.shape).toBe("apart");
    expect(p.d).toBe(capsule(0, 100) + capsule(108, 168));
    expect(p.d.match(/M/g)).toHaveLength(2);
    expect(p.d.match(/Z/g)).toHaveLength(2);
  });

  // 断开点：桥腰收到零（17² + 2·17·ρ − e² ≤ 0.01）的缝宽，ρ 按 max(4, gap + neckReach) 与 neckPow 收
  const cases: { name: string; gap: number; mo: ReturnType<typeof motion>; at: number }[] = [
    { name: "默认参数", gap: GAP, mo: DEF, at: 5.0864 },
    { name: "rho 14", gap: GAP, mo: motion({ rho: 14 }), at: 5.5106 },
    { name: "neckReach 4", gap: GAP, mo: motion({ neckReach: 4 }), at: 7.2129 },
    { name: "neckPow 0.5", gap: GAP, mo: motion({ neckPow: 0.5 }), at: 6.1991 },
    { name: "neckPow 2", gap: GAP, mo: motion({ neckPow: 2 }), at: 3.845 },
    { name: "停稳缝宽 2（收颈位置托底为 4）", gap: 2, mo: DEF, at: 3.3064 },
    { name: "停稳缝宽 3、neckReach 0（收颈位置正好 4）", gap: 3, mo: motion({ neckReach: 0 }), at: 3.3064 },
  ];
  for (const c of cases) {
    it(`断开点：${c.name} 在缝宽 ${c.at} 处`, () => {
      expect(pair(c.at - 0.002, c.mo, c.gap).shape).toBe("neck");
      expect(pair(c.at + 0.002, c.mo, c.gap).shape).toBe("apart");
    });
  }

  it("倒角越大、收颈位置越远、neckPow 越小，断开得越晚", () => {
    const at = (mo: ReturnType<typeof motion>) => {
      let lo = 0;
      let hi = 20;
      for (let i = 0; i < 40; i++) {
        const mid = (lo + hi) / 2;
        if (pair(mid, mo).shape === "apart") hi = mid;
        else lo = mid;
      }
      return hi;
    };
    const base = at(DEF);
    expect(at(motion({ rho: 14 }))).toBeGreaterThan(base);
    expect(at(motion({ neckReach: 4 }))).toBeGreaterThan(base);
    expect(at(motion({ neckPow: 0.5 }))).toBeGreaterThan(base);
    expect(at(motion({ neckPow: 2 }))).toBeLessThan(base);
  });
});

describe("islandPath：drift", () => {
  it("断开后只把副岛整枚挪 drift，主岛不动", () => {
    const p = pair(8, DEF, GAP, 5);
    expect(p.shape).toBe("apart");
    expect(p.d).toBe(capsule(0, 100) + capsule(113, 173));
  });

  it("细颈阶段不受 drift 影响", () => {
    expect(pair(2, DEF, GAP, 5)).toEqual(pair(2));
    expect(pair(2, DEF, GAP, -5)).toEqual(pair(2));
  });

  it("断没断按不带 drift 的缝宽算：刚断开时往回摆也不重新搭桥", () => {
    const p = pair(5.1, DEF, GAP, -6);
    expect(p.shape).toBe("apart");
    expect(p.d).toBe(capsule(0, 100) + capsule(99.1, 159.1));
  });

  it("并拢时不受 drift 影响", () => {
    expect(islandPath(0, 100, 60, 140, GAP, DEF, 9)).toEqual(islandPath(0, 100, 60, 140, GAP, DEF));
  });
});

describe("kickFor", () => {
  // 欠阻尼弹簧 ω = 2π/duration、ζ = 1 − bounce，从静止被踢出初速 v 后的位移：x(t) = v/ωd · e^(−ζωt) · sin(ωd·t)
  const displacement = (v: number, duration: number, bounce: number) => {
    const w = (2 * Math.PI) / duration;
    const z = 1 - bounce;
    const wd = w * Math.sqrt(1 - z * z);
    return { at: (t: number) => (v / wd) * Math.exp(-z * w * t) * Math.sin(wd * t), wd };
  };

  const specs = [
    { peak: 3, duration: 0.4, bounce: 0.3, v: 102.763156 },
    { peak: 6, duration: 0.5, bounce: 0.15, v: 184.566415 },
  ];
  for (const s of specs) {
    it(`峰值 ${s.peak} px、${s.duration} 秒、bounce ${s.bounce}：初速 ${s.v} px/s，第一次过冲正好 ${s.peak} px`, () => {
      const v = kickFor({ peak: s.peak, duration: s.duration, bounce: s.bounce });
      expect(v).toBeCloseTo(s.v, 5);
      const { at, wd } = displacement(v, s.duration, s.bounce);
      // 第一个半周期里逐点取样，最大位移就是第一次过冲
      const halfPeriod = Math.PI / wd;
      let max = 0;
      for (let i = 0; i <= 20000; i++) max = Math.max(max, at((halfPeriod * i) / 20000));
      expect(max).toBeCloseTo(s.peak, 4);
    });
  }

  it("初速与峰值成正比", () => {
    const one = kickFor({ peak: 1, duration: 0.4, bounce: 0.3 });
    expect(kickFor({ peak: 7, duration: 0.4, bounce: 0.3 })).toBeCloseTo(one * 7, 9);
  });
});
