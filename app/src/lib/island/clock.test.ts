// @vitest-environment jsdom
// 时钟与动画值。前半用 manual 模式由 step 推进，钉住数值与回调时序；后半用假定时器驱动真实时间模式，钉住挂起与叫醒。
// 真实时间模式要 requestAnimationFrame，node 环境没有，所以整个文件跑在 jsdom 里。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createClock } from "./clock";
import type { Bezier, Clock, SpringParams } from "./types";

// 与实现里的预设同值；写死在这里，预设被改动时这些用例会跟着挂
const TAP: SpringParams = { duration: 0.22, bounce: 0 };
const POP: SpringParams = { duration: 0.32, bounce: 0.2 };
const SOFT: SpringParams = { duration: 0.34, bounce: 0.12 };
const MORPH: SpringParams = { duration: 0.35, bounce: 0.14 };
const EASE_STD: Bezier = [0.2, 0.8, 0.2, 1];
const EASE_OUT: Bezier = [0.16, 1, 0.3, 1];
const EASE_IN: Bezier = [0.4, 0, 1, 1];

function near(actual: number | null, expected: number, eps = 1e-6): void {
  if (actual === null) throw new Error(`期望 ${expected}，实际是 null`);
  expect(Math.abs(actual - expected), `期望 ${expected}，实际 ${actual}（容差 ${eps}）`).toBeLessThanOrEqual(eps);
}

// 手算的对照：两参弹簧的解析解，x 为相对目标的位移
function springRef({ duration, bounce }: SpringParams, x0: number, v0: number, t: number): { x: number; v: number } {
  const omega = (2 * Math.PI) / duration;
  const zeta = 1 - bounce;
  if (zeta >= 1) {
    const c = v0 + omega * x0;
    const decay = Math.exp(-omega * t);
    return { x: decay * (x0 + c * t), v: decay * (c - omega * (x0 + c * t)) };
  }
  const wd = omega * Math.sqrt(1 - zeta * zeta);
  const b = (v0 + zeta * omega * x0) / wd;
  const decay = Math.exp(-zeta * omega * t);
  const cos = Math.cos(wd * t);
  const sin = Math.sin(wd * t);
  const x = decay * (x0 * cos + b * sin);
  return { x, v: -zeta * omega * x + decay * wd * (b * cos - x0 * sin) };
}

// 贝塞尔的对照：对曲线参数纯二分，与实现里的牛顿法走不同的路
function bezierRef([x1, y1, x2, y2]: Bezier, x: number): number {
  const coord = (a: number, b: number, s: number): number => 3 * a * (1 - s) ** 2 * s + 3 * b * (1 - s) * s ** 2 + s ** 3;
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 100; i++) {
    const mid = (lo + hi) / 2;
    if (coord(x1, x2, mid) < x) lo = mid;
    else hi = mid;
  }
  return coord(y1, y2, (lo + hi) / 2);
}

describe("manual 模式", () => {
  let clock: Clock;
  beforeEach(() => {
    clock = createClock({ manual: true });
  });
  afterEach(() => {
    clock.dispose();
  });

  it("从 0 起步；不排任何动画帧与定时器，真实时间过去也不推进", () => {
    vi.useFakeTimers();
    const raf = vi.spyOn(globalThis, "requestAnimationFrame");
    const timeout = vi.spyOn(globalThis, "setTimeout");
    const manual = createClock({ manual: true });
    expect(manual.now()).toBe(0);
    const v = manual.value(0).spring(100, "pop");
    let fired = 0;
    let frames = 0;
    manual.after(50, () => fired++);
    manual.onFrame(() => frames++);
    manual.requestFrame();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(1000);
    expect(raf).not.toHaveBeenCalled();
    expect(timeout).not.toHaveBeenCalled();
    expect(manual.now()).toBe(0);
    expect(v.get()).toBe(0);
    expect(fired).toBe(0);
    expect(frames).toBe(0);
    manual.step(60);
    expect(fired).toBe(1);
    expect(frames).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
    manual.dispose();
  });

  it("bounce 为 0 的弹簧：各时刻的位移与速度是解析解，且不过冲", () => {
    const v = clock.value(0).spring(100, "tap");
    let at = 0;
    for (const ms of [16, 50, 120, 200]) {
      clock.step(ms - at);
      at = ms;
      const ref = springRef(TAP, -100, 0, ms / 1000);
      near(v.get(), 100 + ref.x);
      near(v.velocity, ref.v);
      expect(v.get()).toBeLessThanOrEqual(100);
    }
    // 写死一个数，防止对照函数和实现一起改错
    const w = clock.value(0).spring(100, "tap");
    clock.step(50);
    near(w.get(), 41.77935463796291);
  });

  it("bounce 大于 0 的弹簧：各时刻是解析解，越过目标再回来", () => {
    const spec = { duration: 0.3, bounce: 0.35 };
    const v = clock.value(20).spring(-30, spec);
    let at = 0;
    let lowest = Infinity;
    for (const ms of [30, 90, 150, 240, 400]) {
      clock.step(ms - at);
      at = ms;
      const ref = springRef(spec, 50, 0, ms / 1000);
      near(v.get(), -30 + ref.x);
      near(v.velocity, ref.v);
      lowest = Math.min(lowest, v.get());
    }
    near(v.get(), -29.76960313806671);
    expect(lowest).toBeLessThan(-32);

    const pop = clock.value(0).spring(100, "pop");
    clock.step(120);
    const ref = springRef(POP, -100, 0, 0.12);
    near(pop.get(), 100 + ref.x);
    near(pop.velocity, ref.v);
  });

  it("停稳后吸附到目标、速度清零，onSettle 只回调一次，回调里读到的是停稳后的值", () => {
    const v = clock.value(0).spring(10, "base");
    let calls = 0;
    let seen: { x: number; velocity: number; settled: boolean } | null = null;
    v.onSettle(() => {
      calls++;
      seen = { x: v.get(), velocity: v.velocity, settled: v.settled };
    });
    clock.step(1000);
    expect(calls).toBe(1);
    expect(seen).toEqual({ x: 10, velocity: 0, settled: true });
    expect(v.get()).toBe(10);
    v.spring(0, "base");
    clock.step(1000);
    expect(calls).toBe(1);
    expect(v.get()).toBe(0);

    // 停稳前退掉登记就不回调
    let dropped = 0;
    v.spring(5, "tap");
    const off = v.onSettle(() => dropped++);
    off();
    clock.step(1000);
    expect(dropped).toBe(0);
    expect(v.get()).toBe(5);

    // 已停稳时登记立即同步回调
    let immediate = 0;
    v.onSettle(() => immediate++);
    expect(immediate).toBe(1);
  });

  it("set 与 0 毫秒补间同步吸附并回调 onSettle；起点已在停稳阈值内的弹簧也同步吸附", () => {
    const v = clock.value(0).spring(80, "pop");
    clock.step(40);
    expect(v.settled).toBe(false);
    expect(v.velocity).not.toBe(0);
    let bySet = 0;
    v.onSettle(() => bySet++);
    v.set(42);
    expect(bySet).toBe(1);
    expect(v.get()).toBe(42);
    expect(v.velocity).toBe(0);
    expect(v.target).toBe(42);
    expect(v.settled).toBe(true);
    clock.step(100);
    expect(v.get()).toBe(42);
    expect(bySet).toBe(1);

    const w = clock.value(0).tween(100, 200);
    clock.step(50);
    let byZero = 0;
    w.onSettle(() => byZero++);
    w.tween(7, 0);
    expect(byZero).toBe(1);
    expect(w.get()).toBe(7);
    expect(w.velocity).toBe(0);
    expect(w.settled).toBe(true);

    const x = clock.value(10);
    let byRest = 0;
    x.spring(10.005, "tap");
    expect(x.settled).toBe(true);
    expect(x.get()).toBe(10.005);
    x.onSettle(() => byRest++);
    expect(byRest).toBe(1);
  });

  it("中途改目标：位置与速度连续，接着走而不是从零速起步", () => {
    const v = clock.value(0).spring(100, "morph");
    clock.step(60);
    const x1 = v.get();
    const v1 = v.velocity;
    expect(v1).toBeGreaterThan(500);

    v.spring(-50, "morph");
    expect(v.get()).toBe(x1);
    expect(v.velocity).toBe(v1);
    expect(v.target).toBe(-50);

    clock.step(1);
    near(v.velocity, springRef(MORPH, x1 + 50, v1, 0.001).v);
    expect(v.velocity).toBeGreaterThan(v1 * 0.8);

    clock.step(15);
    const ref = springRef(MORPH, x1 + 50, v1, 0.016);
    near(v.get(), -50 + ref.x);
    near(v.velocity, ref.v);
    const fromRest = springRef(MORPH, x1 + 50, 0, 0.016);
    expect(Math.abs(v.get() - (-50 + fromRest.x))).toBeGreaterThan(1);
  });

  it("tween：按贝塞尔走（缺省 EASE.out），终点精确等于目标，时长精确", () => {
    const v = clock.value(10).tween(110, 200);
    clock.step(50);
    near(v.get(), 10 + 100 * bezierRef(EASE_OUT, 0.25));
    let settledAt: number | null = null;
    v.onSettle(() => (settledAt = clock.now()));
    clock.step(149.9);
    expect(v.settled).toBe(false);
    expect(v.get()).toBeLessThan(110);
    expect(v.velocity).toBeGreaterThan(0);
    clock.step(0.1);
    expect(v.get()).toBe(110);
    expect(v.velocity).toBe(0);
    expect(v.settled).toBe(true);
    near(settledAt, 200, 1e-9);

    const w = clock.value(0).tween(1, 120, EASE_IN);
    clock.step(60);
    near(w.get(), bezierRef(EASE_IN, 0.5), 1e-7);
    clock.step(60);
    expect(w.get()).toBe(1);
    expect(w.settled).toBe(true);
  });

  it("补间途中改成弹簧不掉速：带着补间当时的速度（贝塞尔斜率）接着走", () => {
    const v = clock.value(0).tween(100, 300, EASE_STD);
    clock.step(90);
    const x1 = v.get();
    const v1 = v.velocity;
    const p = 90 / 300;
    const h = 1e-6;
    const slope = (bezierRef(EASE_STD, p + h) - bezierRef(EASE_STD, p - h)) / (2 * h);
    near(v1, (100 * slope * 1000) / 300, 1e-2);
    expect(v1).toBeGreaterThan(100);

    v.spring(100, "soft");
    expect(v.velocity).toBe(v1);
    clock.step(16);
    near(v.get(), 100 + springRef(SOFT, x1 - 100, v1, 0.016).x);
    near(v.velocity, springRef(SOFT, x1 - 100, v1, 0.016).v);
  });

  it("kick：目标不变、在当前速度上叠加；没走过弹簧用 pop，冲过目标约 12% 再回来", () => {
    const k = clock.value(1).kick(5.5);
    expect(k.settled).toBe(false);
    expect(k.velocity).toBe(5.5);
    expect(k.target).toBe(1);
    let peak = 1;
    const off = clock.onTick(() => (peak = Math.max(peak, k.get())));
    clock.step(16);
    near(k.get(), 1 + springRef(POP, 0, 5.5, 0.016).x);
    clock.step(1000);
    off();
    expect(peak).toBeGreaterThan(1.11);
    expect(peak).toBeLessThan(1.13);
    expect(k.get()).toBe(1);
    expect(k.velocity).toBe(0);
    expect(k.settled).toBe(true);

    // spec 省略时沿用最近一次弹簧：起点已在目标上的 tap 也算走过
    const t = clock.value(0).spring(0, "tap");
    t.kick(5.5);
    clock.step(16);
    near(t.get(), springRef(TAP, 0, 5.5, 0.016).x);
  });

  it("有值在动时 step(100) 切成 25 个 4 ms 子步、tick 次数与之相同；没有值在动时只走一步；frame 订阅在结束时只跑一次", () => {
    const dts: number[] = [];
    const nows: number[] = [];
    let frames = 0;
    let frameNow: number | null = null;
    clock.onTick((now, dt) => {
      dts.push(dt);
      nows.push(now);
    });
    clock.onFrame((now) => {
      frames++;
      frameNow = now;
    });

    // 没有在动的值：不细分，一步走到终点
    clock.step(100);
    expect(dts).toEqual([100]);
    expect(nows).toEqual([100]);
    expect(clock.now()).toBe(100);
    expect(frames).toBe(1);
    expect(frameNow).toBe(100);

    // 没有在动的值但中途有定时器到期：只在到期时刻切开，先跳到到期时刻再跳到终点
    dts.length = 0;
    let idleFiredAt: number | null = null;
    clock.after(30, () => (idleFiredAt = clock.now()));
    clock.step(100);
    expect(dts).toEqual([30, 70]);
    expect(idleFiredAt).toBe(130);
    expect(frames).toBe(2);

    // 有在动的值（补间远长于本用例推进的总时长，全程都在动）：等分成不超过 4 ms 的子步
    clock.value(0).tween(1, 10_000);
    dts.length = 0;
    nows.length = 0;
    clock.step(100);
    expect(dts).toHaveLength(25);
    for (const dt of dts) near(dt, 4, 1e-9);
    for (let i = 1; i < nows.length; i++) expect(nows[i]).toBeGreaterThan(nows[i - 1]);
    expect(nows[nows.length - 1]).toBe(300);
    expect(clock.now()).toBe(300);
    expect(frames).toBe(3);
    expect(frameNow).toBe(300);

    // 不整除：等分成 ceil(10 / 4) = 3 段
    dts.length = 0;
    clock.step(10);
    expect(dts).toHaveLength(3);
    for (const dt of dts) near(dt, 10 / 3, 1e-9);
    expect(frames).toBe(4);

    // 子步中间有定时器到期：在到期时刻切开，多出一次 tick，每段仍不超过 4 ms
    dts.length = 0;
    let firedAt: number | null = null;
    clock.after(5, () => (firedAt = clock.now()));
    clock.step(10);
    expect(dts).toHaveLength(4);
    for (const dt of dts) expect(dt).toBeLessThanOrEqual(4);
    near(dts.reduce((a, b) => a + b, 0), 10, 1e-9);
    near(firedAt, 315, 1e-9);
    expect(frames).toBe(5);

    // step(0) 只触发到期定时器、跑一次 frame
    dts.length = 0;
    clock.step(0);
    expect(dts).toHaveLength(0);
    expect(frames).toBe(6);
  });

  it("退订后的 tick 与 frame 订阅不再回调", () => {
    let ticks = 0;
    let frames = 0;
    const offTick = clock.onTick(() => ticks++);
    const offFrame = clock.onFrame(() => frames++);
    // 没有在动的值，step(8) 只走一步
    clock.step(8);
    expect(ticks).toBe(1);
    expect(frames).toBe(1);
    offTick();
    offFrame();
    clock.step(8);
    expect(ticks).toBe(1);
    expect(frames).toBe(1);
  });

  it("after 在到期时刻回调、读到的 now 正好是到期时刻；同刻按登记先后；回调里新登记的在本次 step 内到期也触发；取消后不触发", () => {
    const log: [string, number][] = [];
    const mark = (tag: string) => () => {
      log.push([tag, clock.now()]);
    };
    clock.after(30, mark("A"));
    clock.after(10, () => {
      mark("B")();
      clock.after(5, mark("D"));
      clock.after(0, mark("E"));
      clock.after(90, mark("H")); // 恰好在本次 step 的末尾到期
      clock.after(200, mark("F"));
    });
    clock.after(20, mark("C"));
    clock.after(10, mark("B2"));
    const cancelG = clock.after(15, mark("G"));
    cancelG();

    clock.step(100);
    expect(log.map(([tag]) => tag)).toEqual(["B", "B2", "E", "D", "C", "A", "H"]);
    const expected: Record<string, number> = { B: 10, B2: 10, E: 10, D: 15, C: 20, A: 30, H: 100 };
    for (const [tag, at] of log) near(at, expected[tag], 1e-9);

    clock.step(109);
    expect(log).toHaveLength(7);
    clock.step(1);
    expect(log[7][0]).toBe("F");
    near(log[7][1], 210, 1e-9);
    cancelG();
  });

  it("非法参数与嵌套 step 抛错，抛错之后时钟还能接着用", () => {
    expect(() => clock.step(-1)).toThrow(RangeError);
    expect(() => clock.step(Number.NaN)).toThrow(RangeError);
    expect(() => clock.after(-5, () => {})).toThrow(RangeError);
    expect(() => clock.value(Number.NaN)).toThrow(TypeError);
    expect(() => clock.value(0).spring(1, { duration: 0.3, bounce: 1 })).toThrow(RangeError);
    expect(() => clock.value(0).spring(1, { duration: 0, bounce: 0 })).toThrow(RangeError);
    clock.after(0, () => clock.step(1));
    expect(() => clock.step(0)).toThrow();
    clock.step(1);
    expect(clock.now()).toBe(1);
  });
});

describe("真实时间模式", () => {
  let clock: Clock;
  beforeEach(() => {
    vi.useFakeTimers();
    clock = createClock();
  });
  afterEach(() => {
    clock.dispose();
  });

  it("空闲时不排帧；值停稳后挂起，不再排动画帧", () => {
    expect(vi.getTimerCount()).toBe(0);
    let frames = 0;
    clock.onFrame(() => frames++);
    vi.advanceTimersByTime(500);
    expect(frames).toBe(0);

    const v = clock.value(0).spring(100, "tap");
    vi.advanceTimersByTime(1000);
    expect(v.settled).toBe(true);
    expect(v.get()).toBe(100);
    expect(frames).toBeGreaterThan(10);

    const raf = vi.spyOn(globalThis, "requestAnimationFrame");
    const settledFrames = frames;
    vi.advanceTimersByTime(5000);
    expect(frames).toBe(settledFrames);
    expect(raf).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("挂起时有未到期的定时器：到点被叫醒，回调里的 now 是到期时刻，之后又挂起", () => {
    let frames = 0;
    clock.onFrame(() => frames++);
    const t0 = clock.now();
    let firedAt: number | null = null;
    clock.after(500, () => (firedAt = clock.now() - t0));
    vi.advanceTimersByTime(499);
    expect(firedAt).toBeNull();
    expect(frames).toBe(0);
    vi.advanceTimersByTime(100);
    near(firedAt, 500, 1e-6);
    vi.advanceTimersByTime(1000);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("挂起很久之后值开始动：把循环叫醒，按真实时长走完，不因补齐空闲时间一步跳到终点", () => {
    let frames = 0;
    clock.onFrame(() => frames++);
    vi.advanceTimersByTime(1000);
    expect(frames).toBe(0);

    const v = clock.value(0).tween(10, 100);
    vi.advanceTimersByTime(50);
    expect(frames).toBeGreaterThan(0);
    expect(v.settled).toBe(false);
    expect(v.get()).toBeGreaterThan(0);
    expect(v.get()).toBeLessThan(10);
    vi.advanceTimersByTime(150);
    expect(v.settled).toBe(true);
    expect(v.get()).toBe(10);
  });

  it("requestFrame 在挂起时叫醒循环出一帧，之后又挂起", () => {
    let frames = 0;
    clock.onFrame(() => frames++);
    vi.advanceTimersByTime(300);
    clock.requestFrame();
    vi.advanceTimersByTime(1000);
    expect(frames).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("dispose 之后不再回调，也不留任何计时器", () => {
    const own = createClock();
    let frames = 0;
    let ticks = 0;
    let fired = 0;
    let settled = 0;
    own.onFrame(() => frames++);
    own.onTick(() => ticks++);
    const v = own.value(0).spring(100, "base");
    v.onSettle(() => settled++);
    own.after(200, () => fired++);
    vi.advanceTimersByTime(50);
    expect(frames).toBeGreaterThan(0);
    const before = { frames, ticks };

    own.dispose();
    vi.advanceTimersByTime(2000);
    expect(frames).toBe(before.frames);
    expect(ticks).toBe(before.ticks);
    expect(fired).toBe(0);
    expect(settled).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});
