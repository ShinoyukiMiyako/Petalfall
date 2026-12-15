// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { createClock } from "./clock";
import { createDigits } from "./digits";
import type { Clock, RollingDigits } from "./types";

const CLASSES = { digits: "digits", dgSlot: "dgSlot", dgCell: "dgCell", dgOld: "dgOld", dgLeaving: "dgLeaving" };

const clocks: Clock[] = [];

afterEach(() => {
  for (const clock of clocks.splice(0)) clock.dispose();
  document.body.replaceChildren();
});

function setup(reduced: () => boolean = () => false): { clock: Clock; d: RollingDigits } {
  const clock = createClock({ manual: true });
  clocks.push(clock);
  const d = createDigits(clock, CLASSES, reduced);
  document.body.appendChild(d.el);
  return { clock, d };
}

/** 还在文档流里的槽（不含退场中的），从左到右。 */
function liveSlots(d: RollingDigits): HTMLElement[] {
  return [...d.el.querySelectorAll<HTMLElement>(".dgSlot")].filter((s) => !s.classList.contains("dgLeaving"));
}

function newCell(slot: HTMLElement): HTMLElement {
  const cells = [...slot.querySelectorAll<HTMLElement>(".dgCell")].filter((c) => !c.classList.contains("dgOld"));
  expect(cells).toHaveLength(1);
  return cells[0];
}

function oldCell(slot: HTMLElement): HTMLElement | null {
  return slot.querySelector<HTMLElement>(".dgOld");
}

function translateY(cell: HTMLElement): number {
  const m = /translateY\((-?[\d.e+-]+)%\)/.exec(cell.style.transform);
  if (m === null) throw new Error(`没有 translateY：「${cell.style.transform}」`);
  return Number(m[1]);
}

/** 在滚的槽此刻的进度：旧字在 -p·100%、新字在 (1-p)·100%，两者必须是同一个 p。 */
function rollProgress(slot: HTMLElement): number {
  const old = oldCell(slot);
  if (old === null) throw new Error("这一位没有在滚");
  const oldY = translateY(old);
  const newY = translateY(newCell(slot));
  expect(newY - oldY).toBeCloseTo(100, 6);
  return -oldY / 100;
}

/** 这一位已经停在某个字上：只剩一个格、没有位移。 */
function expectSettled(slot: HTMLElement, text: string): void {
  expect(oldCell(slot)).toBeNull();
  expect(slot.children).toHaveLength(1);
  const cell = newCell(slot);
  expect(cell.textContent).toBe(text);
  expect(cell.style.transform).toBe("");
}

describe("滚动数字", () => {
  it("隔了很久才变的一位用从容的一档：280 毫秒内旧字上移、新字从下方进，滚完只剩新字", () => {
    const { clock, d } = setup();
    d.set("5");
    expectSettled(liveSlots(d)[0], "5");

    clock.step(1000);
    d.set("6");
    const [slot] = liveSlots(d);
    expect(oldCell(slot)?.textContent).toBe("5");
    expect(newCell(slot).textContent).toBe("6");
    expect(translateY(newCell(slot))).toBeCloseTo(100, 6);

    clock.step(140);
    // 从容档的曲线前后对称，走到一半时进度正好一半
    expect(rollProgress(slot)).toBeCloseTo(0.5, 3);

    clock.step(130);
    const late = rollProgress(slot);
    expect(late).toBeGreaterThan(0.5);
    expect(late).toBeLessThan(1);

    clock.step(20);
    expectSettled(slot, "6");
    expect(d.el.textContent).toBe("6");
  });

  it("变得密时个位直接换字；十位进位时带着个位一起用短的一档滚", () => {
    const { clock, d } = setup();
    d.set("27%");
    clock.step(1000);
    d.set("28%");
    const [tens, units] = liveSlots(d);
    expect(oldCell(units)?.textContent).toBe("7");

    clock.step(100);
    d.set("29%");
    // 上一次滚动还没完就又变了：直接换字，不叠着滚
    expectSettled(units, "9");
    expectSettled(tens, "2");

    clock.step(100);
    d.set("30%");
    expect(oldCell(tens)?.textContent).toBe("2");
    // 个位刚变过 100 毫秒，单看自己不该滚；是十位进位把它带上
    expect(oldCell(units)?.textContent).toBe("9");

    clock.step(60);
    const pt = rollProgress(tens);
    const pu = rollProgress(units);
    expect(pt).toBeGreaterThan(0);
    expect(pt).toBeLessThan(1);
    expect(pu).toBeCloseTo(pt, 9);

    // 短的一档 200 毫秒：190 时还在滚，210 时已经停下（从容档此时还远没到）
    clock.step(130);
    expect(oldCell(tens)).not.toBeNull();
    expect(rollProgress(units)).toBeCloseTo(rollProgress(tens), 9);
    clock.step(20);
    expectSettled(tens, "3");
    expectSettled(units, "0");
    expect(d.el.textContent).toBe("30%");
  });

  it("9% 变 10% 时新的十位从下方滚入，不淡入，与个位同一进度", () => {
    const { clock, d } = setup();
    d.set("9%");
    clock.step(1000);
    d.set("10%");
    const slots = liveSlots(d);
    expect(slots).toHaveLength(3);
    const [tens, units] = slots;
    expect(oldCell(tens)?.textContent).toBe("");
    expect(newCell(tens).textContent).toBe("1");
    expect(translateY(newCell(tens))).toBeCloseTo(100, 6);
    expect(tens.style.opacity).toBe("");

    clock.step(70);
    expect(tens.style.opacity).toBe("");
    const p = rollProgress(tens);
    expect(p).toBeGreaterThan(0);
    expect(rollProgress(units)).toBeCloseTo(p, 9);

    clock.step(70);
    expect(tens.style.opacity).toBe("");
    expect(rollProgress(tens)).toBeCloseTo(0.5, 3);
    expect(rollProgress(units)).toBeCloseTo(0.5, 3);

    clock.step(150);
    expectSettled(tens, "1");
    expectSettled(units, "0");
    expect(d.el.textContent).toBe("10%");
  });

  it("10.0 变 9.9 时高位退场与低位滚动同时长、同进度", () => {
    const { clock, d } = setup();
    d.set("10.0");
    clock.step(1000);
    d.set("9.9");
    const leaving = d.el.querySelectorAll<HTMLElement>(".dgLeaving");
    expect(leaving).toHaveLength(1);
    const gone = leaving[0];
    expect(gone.textContent).toBe("1");
    const slots = liveSlots(d);
    expect(slots.map((s) => newCell(s).textContent)).toEqual(["9", ".", "9"]);
    expect(oldCell(slots[0])?.textContent).toBe("0");
    expect(oldCell(slots[2])?.textContent).toBe("0");

    for (const ms of [70, 70, 70]) {
      clock.step(ms);
      const p = rollProgress(slots[0]);
      expect(rollProgress(slots[2])).toBeCloseTo(p, 9);
      expect(Number(gone.style.opacity)).toBeCloseTo(1 - p, 6);
    }
    // 270 毫秒时退场的高位还在
    clock.step(60);
    expect(gone.isConnected).toBe(true);

    clock.step(20);
    expect(gone.isConnected).toBe(false);
    expect(d.el.querySelectorAll(".dgLeaving")).toHaveLength(0);
    expectSettled(slots[0], "9");
    expectSettled(slots[2], "9");
    expect(d.el.textContent).toBe("9.9");
  });

  it("snap 直接换字，并收掉滚到一半的位", () => {
    const { clock, d } = setup();
    d.set("1");
    clock.step(1000);
    d.set("2", { snap: true });
    expectSettled(liveSlots(d)[0], "2");

    clock.step(1000);
    d.set("3");
    clock.step(100);
    expect(oldCell(liveSlots(d)[0])).not.toBeNull();
    d.set("3", { snap: true });
    expectSettled(liveSlots(d)[0], "3");

    clock.step(1000);
    d.set("10.0", { snap: true });
    clock.step(1000);
    d.set("9.9", { snap: true });
    expect(d.el.querySelectorAll(".dgLeaving")).toHaveLength(0);
    expect(d.el.textContent).toBe("9.9");
  });

  it("减少动画时一律直接换字，开关每次现读", () => {
    let reduced = true;
    const { clock, d } = setup(() => reduced);
    d.set("9%");
    clock.step(1000);
    d.set("10%");
    const slots = liveSlots(d);
    expect(slots.map((s) => newCell(s).textContent)).toEqual(["1", "0", "%"]);
    for (const s of slots) {
      expect(oldCell(s)).toBeNull();
      expect(s.style.opacity).toBe("");
    }
    expect(d.el.textContent).toBe("10%");

    clock.step(1000);
    d.set("9.9");
    expect(d.el.querySelectorAll(".dgLeaving")).toHaveLength(0);
    expect(d.el.textContent).toBe("9.9");

    reduced = false;
    clock.step(1000);
    d.set("9.8");
    expect(oldCell(liveSlots(d)[2])?.textContent).toBe("9");
  });

  it.each([
    ["帧回调排在滚动数字之前", "before"],
    ["帧回调排在滚动数字之后", "after"],
    ["到期的定时器里改字", "timer"],
  ] as const)("隔了一秒才出下一帧时照样滚（%s）", (_name, where) => {
    const clock = createClock({ manual: true });
    clocks.push(clock);
    let pending: string | null = null;
    let d: RollingDigits | null = null;
    const flush = () => {
      if (pending === null) return;
      if (d === null) throw new Error("滚动数字还没建");
      d.set(pending);
      pending = null;
    };
    if (where === "before") clock.onFrame(flush);
    d = createDigits(clock, CLASSES, () => false);
    if (where === "after") clock.onFrame(flush);
    document.body.appendChild(d.el);

    d.set("5");
    // 平稳出几帧后空闲一秒：产品的时钟这段时间挂起，下一帧离上一帧整整一秒
    for (let i = 0; i < 5; i++) clock.step(16);
    if (where === "timer") {
      clock.after(1000, () => {
        pending = "6";
        flush();
      });
    } else pending = "6";
    clock.step(1000);

    const [slot] = liveSlots(d);
    expect(oldCell(slot)?.textContent).toBe("5");
    expect(newCell(slot).textContent).toBe("6");
    clock.step(140);
    expect(rollProgress(slot)).toBeCloseTo(0.5, 3);
    clock.step(150);
    expectSettled(slot, "6");
  });

  it("可见的滚动层对读屏隐藏，滚动中的旧字也在隐藏层里", () => {
    const { clock, d } = setup();
    d.set("9%");
    clock.step(1000);
    d.set("10%");
    const cells = d.el.querySelectorAll<HTMLElement>(".dgCell");
    expect(cells.length).toBeGreaterThan(3);
    for (const cell of cells) {
      const hidden = cell.closest<HTMLElement>('[aria-hidden="true"]');
      expect(hidden).not.toBeNull();
      expect(d.el === hidden || d.el.contains(hidden)).toBe(true);
    }
  });

  it("destroy 之后摘掉元素、退订时钟，不再改 DOM", () => {
    const clock = createClock({ manual: true });
    clocks.push(clock);
    let subs = 0;
    const count = <F>(subscribe: (fn: F) => () => void) => (fn: F) => {
      subs += 1;
      const off = subscribe(fn);
      let live = true;
      return () => {
        if (live) subs -= 1;
        live = false;
        off();
      };
    };
    const tracked: Clock = {
      now: () => clock.now(),
      step: (ms) => clock.step(ms),
      onTick: count((fn: (now: number, dtMs: number) => void) => clock.onTick(fn)),
      onFrame: count((fn: (now: number) => void) => clock.onFrame(fn)),
      after: (ms, fn) => clock.after(ms, fn),
      value: (v) => clock.value(v),
      requestFrame: () => clock.requestFrame(),
      dispose: () => clock.dispose(),
    };
    const d = createDigits(tracked, CLASSES, () => false);
    document.body.appendChild(d.el);
    expect(subs).toBeGreaterThan(0);

    d.set("1");
    clock.step(1000);
    d.set("2");
    clock.step(70);
    const [slot] = liveSlots(d);
    const old = oldCell(slot);
    if (old === null) throw new Error("这一位没有在滚");
    const frozen = [old.style.transform, newCell(slot).style.transform];

    d.destroy();
    expect(d.el.isConnected).toBe(false);
    expect(subs).toBe(0);

    clock.step(500);
    expect([old.style.transform, newCell(slot).style.transform]).toEqual(frozen);
  });
});
