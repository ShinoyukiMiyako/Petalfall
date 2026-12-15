// @vitest-environment jsdom
import { MotionConfig } from "framer-motion";
import { act, useLayoutEffect, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { ISLAND_GEO } from "../../lib/island/constants";
import type { Clock, IslandCause, IslandContext, IslandView, LeadSlot } from "../../lib/island/types";
import { keydown, render, stubResizeObserver } from "../../test/dom";
import { OverlayProvider } from "../overlay";
import type { Tier } from "../tier";
import type { IslandEngine } from "./activity";
import { IslandOutline } from "./IslandOutline";

interface FakeRenderer {
  readonly host: HTMLElement;
  readonly ctx: IslandContext;
  readonly hit: HTMLButtonElement;
  readonly update: Mock<(view: IslandView, prev: IslandView | null, cause: IslandCause) => void>;
  readonly setOpen: Mock<(open: boolean) => void>;
  isOpen(): boolean;
  readonly panelResized: Mock<() => void>;
  width(): number;
  readonly destroy: Mock<() => void>;
  /** setOpen 每次被调时面板容器里的文字。 */
  readonly textAtSetOpen: (string | null)[];
}

const fakes = vi.hoisted(() => ({
  renderers: [] as FakeRenderer[],
}));

vi.mock("../../lib/island/renderer", () => ({
  createOutlineIsland: vi.fn((host: HTMLElement, ctx: IslandContext) => {
    const hit = document.createElement("button");
    // 真渲染器把点击区与面板外壳挂在宿主下面，面板容器在外壳里
    host.append(hit, ctx.panel.el);
    let open = false;
    const textAtSetOpen: (string | null)[] = [];
    const renderer: FakeRenderer = {
      host,
      ctx,
      hit,
      update: vi.fn(),
      setOpen: vi.fn((next: boolean) => {
        textAtSetOpen.push(ctx.panel.el.textContent);
        open = next;
      }),
      isOpen: () => open,
      panelResized: vi.fn(),
      width: () => 120,
      destroy: vi.fn(),
      textAtSetOpen,
    };
    fakes.renderers.push(renderer);
    return renderer;
  }),
}));

type Listener = (view: IslandView, prev: IslandView, cause: IslandCause) => void;

interface FakeEngine extends IslandEngine {
  readonly listeners: Set<Listener>;
  readonly off: Mock<() => void>;
}

const viewAt = (rev: number): IslandView => ({ rev, layout: "none", main: null, under: null, side: null, recentCount: 0, panel: [] });

function fakeEngine(): FakeEngine {
  const listeners = new Set<Listener>();
  const off = vi.fn();
  return {
    view: viewAt(1),
    listeners,
    off,
    on: vi.fn((fn: Listener) => {
      listeners.add(fn);
      return () => {
        off();
        listeners.delete(fn);
      };
    }),
    setPanelOpen: vi.fn(),
    ingest: vi.fn(),
    dispose: vi.fn(),
  };
}

const clock = {} as Clock;

interface HarnessProps {
  engine: IslandEngine;
  open: boolean;
  onOpenChange(open: boolean): void;
  tier?: Tier;
  reduced?: "always" | "never";
  children?: ReactNode;
}

function Harness({ engine, open, onOpenChange, tier = "regular", reduced = "never", children }: HarnessProps) {
  return (
    <OverlayProvider>
      <MotionConfig reducedMotion={reduced}>
        <IslandOutline
          clock={clock}
          engine={engine}
          tier={tier}
          label="活动状态"
          panelLabel="活动面板"
          open={open}
          onOpenChange={onOpenChange}
          renderLead={(slot: LeadSlot) => <span data-lead={slot.id}>方块 {slot.inst?.name}</span>}
        >
          {children ?? (
            <div>
              <p>正文</p>
              <button type="button">暂停</button>
              <button type="button">取消</button>
            </div>
          )}
        </IslandOutline>
      </MotionConfig>
    </OverlayProvider>
  );
}

function only(): FakeRenderer {
  expect(fakes.renderers).toHaveLength(1);
  return fakes.renderers[0];
}

function pointerDown(target: Element) {
  act(() => {
    target.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
  });
}

/** 在别的 React 根的布局副作用里调一次，模拟渲染器在标题栏别处的提交阶段里回调。 */
function FireInLayoutEffect({ fire }: { fire(): void }) {
  useLayoutEffect(fire, [fire]);
  return null;
}

function twoSlots(): { a: HTMLDivElement; b: HTMLDivElement; slots: LeadSlot[] } {
  const a = document.createElement("div");
  const b = document.createElement("div");
  return {
    a,
    b,
    slots: [
      { id: 1, el: a, inst: { id: "x", name: "甲" }, icon: null },
      { id: 2, el: b, inst: { id: "y", name: "乙" }, icon: null },
    ],
  };
}

beforeEach(() => {
  fakes.renderers.length = 0;
  stubResizeObserver();
});

describe("IslandOutline", () => {
  it("挂载时建一次渲染器、用 mount 画出当前视图并订阅引擎，引擎的结构变化转给渲染器；卸载时退订并销毁", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    expect(r.update).toHaveBeenCalledTimes(1);
    expect(r.update).toHaveBeenCalledWith(engine.view, null, { type: "mount" });
    expect(engine.on).toHaveBeenCalledTimes(1);
    expect(engine.listeners.size).toBe(1);

    const next = viewAt(2);
    act(() => {
      for (const fn of engine.listeners) fn(next, engine.view, { type: "launch" });
    });
    expect(r.update).toHaveBeenLastCalledWith(next, engine.view, { type: "launch" });
    expect(fakes.renderers).toHaveLength(1);

    view.unmount();
    expect(engine.off).toHaveBeenCalledTimes(1);
    expect(engine.listeners.size).toBe(0);
    expect(r.destroy).toHaveBeenCalledTimes(1);
  });

  it("点击区带 aria-haspopup=dialog 与传入的读屏名称，收着时点击请求打开", () => {
    const onOpenChange = vi.fn();
    render(<Harness engine={fakeEngine()} open={false} onOpenChange={onOpenChange} />);
    const { hit } = only();
    expect(hit.getAttribute("aria-haspopup")).toBe("dialog");
    expect(hit.getAttribute("aria-label")).toBe("活动状态");
    expect(hit.getAttribute("aria-expanded")).toBe("false");
    act(() => hit.click());
    expect(onOpenChange).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(true);
  });

  it("面板容器只在正文挂着的时段是 dialog：收起着没有角色，点开带上角色与读屏名称，收起停稳后摘掉", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const panel = r.ctx.panel.el;
    expect(panel.getAttribute("data-tauri-drag-region")).toBe("false");
    expect(panel.hasAttribute("role")).toBe(false);
    expect(panel.hasAttribute("aria-label")).toBe(false);

    view.rerender(<Harness engine={engine} open onOpenChange={vi.fn()} />);
    expect(panel.getAttribute("role")).toBe("dialog");
    expect(panel.getAttribute("aria-label")).toBe("活动面板");

    view.rerender(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    expect(panel.getAttribute("role")).toBe("dialog");
    act(() => r.ctx.openSettled(false));
    expect(panel.hasAttribute("role")).toBe(false);
    expect(panel.hasAttribute("aria-label")).toBe(false);
  });

  it("打开时正文先画进面板容器再调 setOpen(true)，焦点落在面板容器上、不落在第一个按钮上", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    expect(r.ctx.panel.el.textContent).toBe("");
    expect(r.setOpen).not.toHaveBeenCalled();

    view.rerender(<Harness engine={engine} open onOpenChange={vi.fn()} />);
    expect(r.setOpen).toHaveBeenCalledTimes(1);
    expect(r.setOpen).toHaveBeenCalledWith(true);
    expect(r.textAtSetOpen).toEqual(["正文暂停取消"]);
    expect(r.hit.getAttribute("aria-expanded")).toBe("true");
    expect(r.ctx.panel.el.querySelector("button")?.textContent).toBe("暂停");
    expect(document.activeElement).toBe(r.ctx.panel.el);
  });

  it("关上后正文留到 openSettled(false) 才卸掉，焦点还给点击区", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open onOpenChange={vi.fn()} />);
    const r = only();
    expect(r.ctx.panel.el.contains(document.activeElement)).toBe(true);

    view.rerender(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    expect(r.setOpen).toHaveBeenLastCalledWith(false);
    expect(document.activeElement).toBe(r.hit);
    expect(r.ctx.panel.el.textContent).toBe("正文暂停取消");

    act(() => r.ctx.openSettled(false));
    expect(r.ctx.panel.el.textContent).toBe("");
    expect(r.ctx.panel.el.childElementCount).toBe(0);
  });

  it("Esc 请求关上", () => {
    const onOpenChange = vi.fn();
    render(<Harness engine={fakeEngine()} open onOpenChange={onOpenChange} />);
    keydown(document.body, "Escape");
    expect(onOpenChange).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("在岛与面板之外按下指针请求关上，在面板里或点击区上按下不会", () => {
    const onOpenChange = vi.fn();
    render(<Harness engine={fakeEngine()} open onOpenChange={onOpenChange} />);
    const r = only();
    const outside = document.createElement("div");
    document.body.append(outside);

    pointerDown(r.ctx.panel.el.querySelector("p") as Element);
    pointerDown(r.hit);
    expect(onOpenChange).not.toHaveBeenCalled();

    pointerDown(outside);
    expect(onOpenChange).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
    outside.remove();
  });

  it("焦点移出面板请求关上，在面板里挪动不会", () => {
    const onOpenChange = vi.fn();
    render(<Harness engine={fakeEngine()} open onOpenChange={onOpenChange} />);
    const r = only();
    const [pause, cancel] = r.ctx.panel.el.querySelectorAll("button");
    expect(document.activeElement).toBe(r.ctx.panel.el);

    act(() => pause.focus());
    act(() => cancel.focus());
    expect(onOpenChange).not.toHaveBeenCalled();

    const outside = document.createElement("button");
    document.body.append(outside);
    act(() => outside.focus());
    expect(onOpenChange).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
    outside.remove();
  });

  it("leadsChanged 给出槽位后，微任务里 renderLead 的内容画进对应槽位，槽位撤掉后内容卸掉", async () => {
    render(<Harness engine={fakeEngine()} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const { a, b, slots } = twoSlots();
    r.ctx.leadsChanged(slots);
    // 同步阶段还没写：写入排在微任务里
    expect(a.textContent).toBe("");
    await act(async () => undefined);
    expect(a.textContent).toBe("方块 甲");
    expect(b.textContent).toBe("方块 乙");

    await act(async () => r.ctx.leadsChanged([slots[1]]));
    expect(a.textContent).toBe("");
    expect(a.childElementCount).toBe(0);
    expect(b.textContent).toBe("方块 乙");
  });

  it("同一段脚本里多次 leadsChanged 只按最后一次写", async () => {
    render(<Harness engine={fakeEngine()} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const { a, b, slots } = twoSlots();
    await act(async () => {
      r.ctx.leadsChanged(slots);
      r.ctx.leadsChanged([slots[1]]);
    });
    expect(a.childElementCount).toBe(0);
    expect(b.textContent).toBe("方块 乙");
  });

  it("卸载前排着的槽位，卸载之后不再写入", async () => {
    const view = render(<Harness engine={fakeEngine()} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const { a, b, slots } = twoSlots();
    const error = vi.spyOn(console, "error");
    r.ctx.leadsChanged(slots);
    view.unmount();
    await act(async () => undefined);
    expect(a.childElementCount).toBe(0);
    expect(b.childElementCount).toBe(0);
    expect(error).not.toHaveBeenCalled();
  });

  it("在别的 React 提交的布局副作用里回调 leadsChanged：不报 React 警告，槽位内容照样画上", async () => {
    render(<Harness engine={fakeEngine()} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const { a, b, slots } = twoSlots();
    const error = vi.spyOn(console, "error");
    render(<FireInLayoutEffect fire={() => r.ctx.leadsChanged(slots)} />);
    await act(async () => undefined);
    expect(error).not.toHaveBeenCalled();
    expect(a.textContent).toBe("方块 甲");
    expect(b.textContent).toBe("方块 乙");
  });

  it("档位变了：geo 原地换成新档的尺寸，并按 geo 重摆", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open={false} onOpenChange={vi.fn()} />);
    const r = only();
    const geo = r.ctx.geo;
    expect(geo).toEqual(ISLAND_GEO.regular);
    r.update.mockClear();

    view.rerender(<Harness engine={engine} open={false} onOpenChange={vi.fn()} tier="wide" />);
    expect(r.ctx.geo).toBe(geo);
    expect(geo).toEqual(ISLAND_GEO.wide);
    expect(r.update).toHaveBeenCalledTimes(1);
    expect(r.update).toHaveBeenCalledWith(engine.view, engine.view, { type: "geo" });
    expect(fakes.renderers).toHaveLength(1);
  });

  it("ctx.reduced() 跟随应用的减少动画开关，开关变了不重建渲染器", () => {
    const engine = fakeEngine();
    const view = render(<Harness engine={engine} open={false} onOpenChange={vi.fn()} reduced="never" />);
    const r = only();
    expect(r.ctx.reduced()).toBe(false);

    view.rerender(<Harness engine={engine} open={false} onOpenChange={vi.fn()} reduced="always" />);
    expect(r.ctx.reduced()).toBe(true);
    expect(fakes.renderers).toHaveLength(1);
  });
});
