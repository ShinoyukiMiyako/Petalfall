// 状态岛的时钟与动画值。所有会动的量都挂在时钟上按同一条时间推进：弹簧是解析解、补间按缓动曲线求值，
// 结果与推进步怎么切无关，所以测试里用 manual 模式手动 step 得到的画面与真实出帧一致。
// 真实时间模式下只在有东西要动时出帧，全部停稳就挂起；挂起期间的时间在下次被用到时补齐到真实经过的时长。

import { EASE, SPRINGS, bezier, type BezierCurve } from "./ease";
import type { Bezier, Clock, SpringSpec, Value } from "./types";

// 子步上限：弹簧本身是解析解、与步长无关，子步只决定 tick 订阅与停稳判定的粒度
const SUBSTEP_MAX_MS = 4;
const REST_DELTA = 0.01;
const REST_SPEED = 0.01;
// 时间由一串小数步累加而成，补间的终点按这个容差认，免得差一丝浮点误差就晚一个子步落定
const TIME_EPS_MS = 1e-6;

interface ResolvedSpring {
  readonly omega: number;
  readonly zeta: number;
}

type Motion =
  | { readonly kind: "spring"; readonly t0: number; readonly x0: number; readonly v0: number; readonly sp: ResolvedSpring }
  | { readonly kind: "tween"; readonly t0: number; readonly from: number; readonly ms: number; readonly curve: BezierCurve };

interface Timer {
  readonly due: number;
  readonly fn: () => void;
}

function assertFinite(x: number, what: string): void {
  if (!Number.isFinite(x)) throw new TypeError(`${what}要是有限数：${x}`);
}

function assertMs(ms: number, what: string): void {
  if (!Number.isFinite(ms) || ms < 0) throw new RangeError(`${what}的毫秒数要是非负有限数：${ms}`);
}

// 与 lib/motion.ts 的 springAt 同一组公式，参数换成已解出的 omega 与 zeta，好接受非预设的弹簧
function springAt(omega: number, zeta: number, x0: number, v0: number, t: number): { x: number; v: number } {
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

function resolveSpring(spec: SpringSpec): ResolvedSpring {
  const params = typeof spec === "string" ? (Object.hasOwn(SPRINGS, spec) ? SPRINGS[spec] : undefined) : spec;
  if (params === undefined) throw new Error(`没有这个弹簧预设：${String(spec)}`);
  const { duration, bounce } = params;
  if (!(Number.isFinite(duration) && duration > 0)) throw new RangeError(`弹簧的 duration 要是正数（秒）：${duration}`);
  // bounce < 0 会落进临界阻尼分支却按过阻尼的参数算，bounce = 1 永不停稳
  if (!(Number.isFinite(bounce) && bounce >= 0 && bounce < 1)) throw new RangeError(`弹簧的 bounce 要在 [0, 1) 内：${bounce}`);
  return { omega: (2 * Math.PI) / duration, zeta: 1 - bounce };
}

const noop = (): void => {};

export function createClock(options?: { manual?: boolean }): Clock {
  const manual = options?.manual === true;
  if (!manual && typeof requestAnimationFrame !== "function") {
    throw new Error("当前环境没有 requestAnimationFrame，不能用真实时间驱动时钟，请改用 manual 模式");
  }

  let now = 0;
  let busy = false;
  let inFrames = false;
  let disposed = false;
  const timers: Timer[] = []; // 按 due 升序，同一时刻按登记先后
  const tickSubs = new Set<(now: number, dtMs: number) => void>();
  const frameSubs = new Set<(now: number) => void>();
  const active = new Set<AnimatedValue>(); // 正在动的值

  // 真实时间驱动的状态。raf 与 sleepTimer 互斥：在出帧时不另排叫醒，挂起时才靠 setTimeout 等下一个定时器。
  let raf: number | null = null;
  let sleepTimer: ReturnType<typeof setTimeout> | null = null;
  // 与当前 now 对应的真实时刻（performance.now 的时基，与 rAF 回调参数一致）
  let lastReal = manual ? 0 : performance.now();
  let frameWanted = false;

  function fireDue(t: number): void {
    while (!disposed && timers.length > 0 && timers[0].due <= t) {
      const timer = timers[0];
      timers.splice(0, 1);
      timer.fn();
    }
  }

  // 推进到 t：先把所有在动的值推到 t，再回调停稳，最后跑 tick 订阅
  function advanceTo(t: number): void {
    const dt = t - now;
    if (dt <= 0) return;
    now = t;
    const waiters: Array<() => void> = [];
    for (const value of active) {
      const fired = value.advance(t);
      if (fired !== null) waiters.push(...fired);
    }
    for (const fn of waiters) {
      if (disposed) return;
      fn();
    }
    for (const fn of [...tickSubs]) if (tickSubs.has(fn)) fn(now, dt);
  }

  function runFrames(): void {
    inFrames = true;
    try {
      for (const fn of [...frameSubs]) if (frameSubs.has(fn)) fn(now);
    } finally {
      inFrames = false;
    }
  }

  function step(ms: number): void {
    assertMs(ms, "step ");
    if (disposed) return;
    if (busy) throw new Error("clock.step 不能在时钟回调里嵌套调用");
    busy = true;
    // 这一步收尾时会出帧，之前登记的出帧请求由它满足
    frameWanted = false;
    try {
      const end = now + ms;
      fireDue(now);
      while (!disposed && now < end) {
        const due = timers.length > 0 ? timers[0].due : Infinity;
        // 有值在动时把剩下的一段等分成不超过 4 ms 的子步；没有时直接跳到下一个到期时刻或终点，
        // 隔了很久才补齐时不空转几万个子步
        let to = end;
        if (active.size > 0) {
          const rest = end - now;
          const parts = Math.ceil(rest / SUBSTEP_MAX_MS);
          if (parts > 1) to = now + rest / parts;
        }
        // 子步内有定时器到期就在到期时刻切开：回调里读到的 now() 恰好是到期时刻，结果也不随 step 的切法变化
        advanceTo(due < to ? due : to);
        fireDue(now);
      }
      if (!disposed) runFrames();
    } finally {
      busy = false;
    }
    schedule();
  }

  // ---- 真实时间驱动 ----

  function clearSleep(): void {
    if (sleepTimer !== null) {
      clearTimeout(sleepTimer);
      sleepTimer = null;
    }
  }

  // 挂起期间被用到时，把时间对齐到真实时刻：新起的动画与新排的定时器要从「现在」算起，不能从挂起那一刻算。
  // 只挪到最近一个没触发的定时器为止，越过的部分留给下一步按到期时刻依次触发。
  function catchUp(): void {
    if (manual || disposed || busy || raf !== null || active.size > 0) return;
    const gap = performance.now() - lastReal;
    if (gap <= 0) return;
    const due = timers.length > 0 ? timers[0].due : Infinity;
    const advance = Math.min(gap, Math.max(0, due - now));
    now += advance;
    lastReal += advance;
  }

  function stepToReal(real: number): void {
    const gap = Math.max(0, real - lastReal);
    lastReal += gap;
    step(gap);
  }

  function loop(ts: number): void {
    raf = null;
    if (disposed) return;
    stepToReal(ts);
  }

  function onSleepTimer(): void {
    sleepTimer = null;
    if (disposed) return;
    stepToReal(performance.now());
  }

  function startFrames(): void {
    clearSleep();
    raf = requestAnimationFrame(loop);
  }

  function wake(): void {
    if (manual || disposed || busy || raf !== null) return;
    startFrames();
  }

  // 每一步结束后决定接下来怎么走：还有在动的值或有人要帧就排下一帧，否则挂起，有定时器时按最近的到期时刻叫醒
  function schedule(): void {
    if (manual || disposed || raf !== null) return;
    if (active.size > 0 || frameWanted) {
      startFrames();
      return;
    }
    armSleep();
  }

  function armSleep(): void {
    clearSleep();
    if (timers.length === 0) return;
    const lag = performance.now() - lastReal;
    sleepTimer = setTimeout(onSleepTimer, Math.max(0, timers[0].due - now - lag));
  }

  function after(ms: number, fn: () => void): () => void {
    assertMs(ms, "after ");
    if (disposed) return noop;
    catchUp();
    const timer: Timer = { due: now + ms, fn };
    // 同一时刻到期的按登记先后：插到所有 due 不大于它的定时器之后
    let lo = 0;
    let hi = timers.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (timers[mid].due <= timer.due) lo = mid + 1;
      else hi = mid;
    }
    timers.splice(lo, 0, timer);
    if (!manual && !busy && raf === null) armSleep();
    return () => {
      const at = timers.indexOf(timer);
      if (at !== -1) timers.splice(at, 1);
    };
  }

  function requestFrame(): void {
    if (manual || disposed) return;
    // 在定时器或 tick 回调里请求的帧，由这一步收尾的出帧满足；只有出帧回调里的请求要再排一帧
    if (busy && !inFrames) return;
    frameWanted = true;
    wake();
  }

  function dispose(): void {
    disposed = true;
    if (raf !== null) {
      cancelAnimationFrame(raf);
      raf = null;
    }
    clearSleep();
    timers.length = 0;
    tickSubs.clear();
    frameSubs.clear();
    active.clear();
  }

  // ---- 会动的值 ----
  // 动画以起点（时刻、相对目标的位移、初速度）记下，每个子步按解析解从起点直接求当前位置，
  // 结果与子步怎么切无关；改目标、叠加速度时以当前位置与速度为新起点。

  class AnimatedValue implements Value {
    private x: number;
    private v = 0;
    private goal: number;
    private motion: Motion | null = null;
    // 最近一次用过的弹簧参数，kick 不指定时沿用
    private lastSpring: ResolvedSpring | null = null;
    private waiters: Array<() => void> = [];

    constructor(initial: number) {
      assertFinite(initial, "动画值的初值");
      this.x = initial;
      this.goal = initial;
    }

    get(): number {
      return this.x;
    }
    get velocity(): number {
      return this.v;
    }
    get target(): number {
      return this.goal;
    }
    get settled(): boolean {
      return this.motion === null;
    }

    spring(target: number, spec: SpringSpec): this {
      assertFinite(target, "spring 的目标");
      this.startSpring(target, resolveSpring(spec), this.v);
      return this;
    }

    tween(target: number, ms: number, ease: Bezier = EASE.out): this {
      assertFinite(target, "tween 的目标");
      assertMs(ms, "tween ");
      const curve = bezier(ease[0], ease[1], ease[2], ease[3]);
      this.goal = target;
      if (ms === 0) {
        for (const fn of this.settle()) fn();
        return this;
      }
      catchUp();
      const from = this.x;
      this.motion = { kind: "tween", t0: now, from, ms, curve };
      this.v = ((target - from) * curve.slope(0) * 1000) / ms;
      active.add(this);
      wake();
      return this;
    }

    set(value: number): this {
      assertFinite(value, "set 的值");
      this.goal = value;
      for (const fn of this.settle()) fn();
      return this;
    }

    // spec 可省：沿用正在走或最近走过的弹簧，从没走过弹簧时用 pop
    kick(velocityPerSec: number, spec?: SpringSpec): this {
      assertFinite(velocityPerSec, "kick 的速度");
      const sp = spec !== undefined ? resolveSpring(spec) : this.lastSpring !== null ? this.lastSpring : resolveSpring("pop");
      this.startSpring(this.goal, sp, this.v + velocityPerSec);
      return this;
    }

    // 已停稳时立即回调；返回取消登记的函数
    onSettle(fn: () => void): () => void {
      if (this.motion === null) {
        fn();
        return noop;
      }
      this.waiters.push(fn);
      return () => {
        const at = this.waiters.indexOf(fn);
        if (at !== -1) this.waiters.splice(at, 1);
      };
    }

    // 推到时刻 t；停稳了返回待回调的 onSettle，否则返回 null。只由时钟推进时调用。
    advance(t: number): Array<() => void> | null {
      const m = this.motion;
      if (m === null) throw new Error("没在动的值不该留在推进集合里");
      const elapsed = t - m.t0;
      if (m.kind === "spring") {
        const s = springAt(m.sp.omega, m.sp.zeta, m.x0, m.v0, elapsed / 1000);
        if (Math.abs(s.x) < REST_DELTA && Math.abs(s.v) < REST_SPEED) return this.settle();
        this.x = this.goal + s.x;
        this.v = s.v;
        return null;
      }
      if (elapsed >= m.ms - TIME_EPS_MS) return this.settle();
      const p = elapsed / m.ms;
      const span = this.goal - m.from;
      this.x = m.from + span * m.curve.ease(p);
      this.v = (span * m.curve.slope(p) * 1000) / m.ms;
      return null;
    }

    private startSpring(target: number, sp: ResolvedSpring, v0: number): void {
      this.goal = target;
      this.lastSpring = sp;
      const x0 = this.x - target;
      if (Math.abs(x0) < REST_DELTA && Math.abs(v0) < REST_SPEED) {
        for (const fn of this.settle()) fn();
        return;
      }
      catchUp();
      this.v = v0;
      this.motion = { kind: "spring", t0: now, x0, v0, sp };
      active.add(this);
      wake();
    }

    // 吸附到目标并停下，交出待回调的 onSettle（由调用方决定何时回调）
    private settle(): Array<() => void> {
      this.x = this.goal;
      this.v = 0;
      this.motion = null;
      active.delete(this);
      const waiters = this.waiters;
      this.waiters = [];
      return waiters;
    }
  }

  return {
    now: () => {
      catchUp();
      return now;
    },
    step,
    onTick: (fn) => {
      if (disposed) return noop;
      tickSubs.add(fn);
      return () => {
        tickSubs.delete(fn);
      };
    },
    onFrame: (fn) => {
      if (disposed) return noop;
      frameSubs.add(fn);
      return () => {
        frameSubs.delete(fn);
      };
    },
    after,
    value: (initial) => new AnimatedValue(initial),
    requestFrame,
    dispose,
  };
}
