// @vitest-environment jsdom
import { MotionConfig } from "framer-motion";
import { act, StrictMode } from "react";
import { afterEach, describe, expect, it, vi, type Mock } from "vitest";
import type { Clock, IslandCause, IslandView } from "../../lib/island/types";
import { render } from "../../test/dom";
import type { Activities, EngineOptions, IslandEngine } from "./activity";
import type { SourceInput } from "./sources";
import { useIslandEngine, type IslandEngineHandle } from "./useIslandEngine";

interface FakeClock extends Clock {
  readonly requestFrame: Mock<() => void>;
}

interface FakeEngine extends IslandEngine {
  readonly options: EngineOptions;
  readonly ingest: Mock<(activities: Activities) => void>;
  /** 结构变化：换一份新视图并通知订阅者。 */
  restructure(): void;
  /** 只有进度在变：只请求一帧，不通知。 */
  progress(): void;
}

const fakes = vi.hoisted(() => {
  const order: string[] = [];
  const clocks: FakeClock[] = [];
  const engines: FakeEngine[] = [];
  const snapshots: { input: SourceInput; activities: Activities }[] = [];
  const dismissSession = vi.fn();

  const viewAt = (rev: number): IslandView => ({ rev, layout: "none", main: null, under: null, side: null, recentCount: 0, panel: [] });

  const createClock = (): FakeClock => {
    const clock: FakeClock = {
      now: vi.fn<Clock["now"]>(),
      step: vi.fn<Clock["step"]>(),
      onTick: vi.fn<Clock["onTick"]>(),
      onFrame: vi.fn<Clock["onFrame"]>(),
      after: vi.fn<Clock["after"]>(),
      value: vi.fn<Clock["value"]>(),
      requestFrame: vi.fn<() => void>(),
      dispose: vi.fn(() => {
        order.push("clock");
      }),
    };
    clocks.push(clock);
    return clock;
  };

  const createIslandEngine = (options: EngineOptions): FakeEngine => {
    const listeners = new Set<(view: IslandView, prev: IslandView, cause: IslandCause) => void>();
    let view = viewAt(0);
    const engine: FakeEngine = {
      options,
      get view() {
        return view;
      },
      on(fn) {
        listeners.add(fn);
        return () => {
          listeners.delete(fn);
        };
      },
      ingest: vi.fn<(activities: Activities) => void>(),
      setPanelOpen: vi.fn<(open: boolean) => void>(),
      dispose: vi.fn(() => {
        order.push("engine");
      }),
      restructure() {
        const prev = view;
        view = viewAt(prev.rev + 1);
        for (const fn of listeners) fn(view, prev, { type: "task-add" });
      },
      progress() {
        options.clock.requestFrame();
      },
    };
    engines.push(engine);
    return engine;
  };

  const readActivities = (input: SourceInput): Activities => {
    const activities: Activities = { launches: [], games: [], ended: [], alerts: [], tasks: [], queued: 0, finished: new Set() };
    snapshots.push({ input, activities });
    return activities;
  };

  return { order, clocks, engines, snapshots, dismissSession, createClock, createIslandEngine, readActivities };
});

vi.mock("../../lib/island/clock", () => ({ createClock: fakes.createClock }));
vi.mock("./engine", () => ({ createIslandEngine: fakes.createIslandEngine }));
vi.mock("./sources", () => ({ readActivities: fakes.readActivities }));
vi.mock("../../state/launcher", () => ({ useLauncherActions: () => ({ dismissSession: fakes.dismissSession }) }));

afterEach(() => {
  fakes.order.length = 0;
  fakes.clocks.length = 0;
  fakes.engines.length = 0;
  fakes.snapshots.length = 0;
  fakes.dismissSession.mockClear();
});

const instanceName = (id: string) => `实例 ${id}`;

function inputOf(overrides: Partial<SourceInput> = {}): SourceInput {
  return { sessions: [], tasks: [], instanceName, stopping: new Set(), ...overrides };
}

function Probe({ input, seen }: { input: SourceInput; seen: IslandEngineHandle[] }) {
  seen.push(useIslandEngine(input));
  return null;
}

function onlyEngine(): FakeEngine {
  expect(fakes.engines).toHaveLength(1);
  return fakes.engines[0];
}

/** 让排在微任务里的送入与卸载时的释放跑完。 */
async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
}

describe("useIslandEngine", () => {
  it("挂载时送入一次快照，input 的某一项变了再送，同样的 input 重渲染不再送", async () => {
    const seen: IslandEngineHandle[] = [];
    const first = inputOf();
    const view = render(<Probe input={first} seen={seen} />);
    const engine = onlyEngine();
    // 送入排在提交之后的微任务里，提交刚结束时还没送
    expect(engine.ingest).not.toHaveBeenCalled();
    await flushMicrotasks();
    expect(engine.ingest).toHaveBeenCalledTimes(1);
    expect(engine.ingest).toHaveBeenLastCalledWith(fakes.snapshots[0].activities);
    expect(fakes.snapshots[0].input).toEqual(first);

    // 外层每次渲染都拼一个新对象，四项都没换：不重送
    view.rerender(<Probe input={{ ...first }} seen={seen} />);
    await flushMicrotasks();
    expect(engine.ingest).toHaveBeenCalledTimes(1);

    const stopping = new Set(["s1"]);
    view.rerender(<Probe input={{ ...first, stopping }} seen={seen} />);
    await flushMicrotasks();
    expect(engine.ingest).toHaveBeenCalledTimes(2);
    expect(engine.ingest).toHaveBeenLastCalledWith(fakes.snapshots[1].activities);
    expect(fakes.snapshots[1].input.stopping).toBe(stopping);

    // 时钟与引擎在整个生命里只建一次
    expect(fakes.clocks).toHaveLength(1);
    expect(new Set(seen.map((handle) => handle.engine))).toEqual(new Set([engine]));
    expect(new Set(seen.map((handle) => handle.clock))).toEqual(new Set([fakes.clocks[0]]));
  });

  it("引擎用同一台时钟、墙上时钟取 Date.now、收起会话交给状态容器", () => {
    render(<Probe input={inputOf()} seen={[]} />);
    const engine = onlyEngine();
    expect(engine.options.clock).toBe(fakes.clocks[0]);
    vi.spyOn(Date, "now").mockReturnValue(1_234_567);
    expect(engine.options.now()).toBe(1_234_567);
    engine.options.dismiss("session-7");
    expect(fakes.dismissSession).toHaveBeenCalledExactlyOnceWith("session-7");
  });

  it("减少动画开关变了，引擎现读到新值，不重建", () => {
    const input = inputOf();
    const view = render(
      <MotionConfig reducedMotion="never">
        <Probe input={input} seen={[]} />
      </MotionConfig>,
    );
    const engine = onlyEngine();
    expect(engine.options.reduced()).toBe(false);

    view.rerender(
      <MotionConfig reducedMotion="always">
        <Probe input={input} seen={[]} />
      </MotionConfig>,
    );
    expect(engine.options.reduced()).toBe(true);

    view.rerender(
      <MotionConfig reducedMotion="never">
        <Probe input={input} seen={[]} />
      </MotionConfig>,
    );
    expect(engine.options.reduced()).toBe(false);
    expect(fakes.engines).toEqual([engine]);
    expect(fakes.clocks).toHaveLength(1);
  });

  it("结构变化让 view 换成引擎的新视图，进度变化不重渲染", () => {
    const seen: IslandEngineHandle[] = [];
    render(<Probe input={inputOf()} seen={seen} />);
    const engine = onlyEngine();
    const renders = seen.length;
    const before = seen[renders - 1].view;
    expect(before).toBe(engine.view);

    act(() => engine.progress());
    expect(fakes.clocks[0].requestFrame).toHaveBeenCalledTimes(1);
    expect(seen).toHaveLength(renders);

    act(() => engine.restructure());
    expect(seen).toHaveLength(renders + 1);
    const after = seen[renders].view;
    expect(after).not.toBe(before);
    expect(after).toBe(engine.view);
    expect(after.rev).toBe(before.rev + 1);
  });

  it("同一轮里连改两次只送一次，送的是后一次的输入", async () => {
    const view = render(<Probe input={inputOf()} seen={[]} />);
    await flushMicrotasks();
    const engine = onlyEngine();
    expect(engine.ingest).toHaveBeenCalledTimes(1);

    const middle = inputOf({ stopping: new Set(["s1"]) });
    const last = inputOf({ stopping: new Set(["s2"]) });
    view.rerender(<Probe input={middle} seen={[]} />);
    view.rerender(<Probe input={last} seen={[]} />);
    expect(engine.ingest).toHaveBeenCalledTimes(1);

    await flushMicrotasks();
    expect(engine.ingest).toHaveBeenCalledTimes(2);
    expect(fakes.snapshots).toHaveLength(2);
    expect(fakes.snapshots[1].input.stopping).toBe(last.stopping);
    expect(engine.ingest).toHaveBeenLastCalledWith(fakes.snapshots[1].activities);
  });

  it("卸载后排着的那次送入不再执行", async () => {
    const view = render(<Probe input={inputOf()} seen={[]} />);
    await flushMicrotasks();
    const engine = onlyEngine();
    expect(engine.ingest).toHaveBeenCalledTimes(1);

    view.rerender(<Probe input={inputOf({ stopping: new Set(["s1"]) })} seen={[]} />);
    view.unmount();
    await flushMicrotasks();
    expect(engine.ingest).toHaveBeenCalledTimes(1);
    expect(fakes.snapshots).toHaveLength(1);
    expect(fakes.order).toEqual(["engine", "clock"]);
  });

  it("卸载时先释放引擎、再释放时钟，各一次", async () => {
    const view = render(<Probe input={inputOf()} seen={[]} />);
    await flushMicrotasks();
    expect(fakes.order).toEqual([]);

    view.unmount();
    await flushMicrotasks();
    expect(fakes.order).toEqual(["engine", "clock"]);
  });

  it("严格模式的二次执行不释放正在用的时钟与引擎", async () => {
    const seen: IslandEngineHandle[] = [];
    const view = render(
      <StrictMode>
        <Probe input={inputOf()} seen={seen} />
      </StrictMode>,
    );
    await flushMicrotasks();
    expect(fakes.order).toEqual([]);
    expect(fakes.clocks).toHaveLength(1);
    const engine = onlyEngine();
    // 二次执行的副作用重跑合并成一次送入
    expect(engine.ingest).toHaveBeenCalledTimes(1);

    // 二次执行之后订阅仍然接着：结构变化照样换视图
    act(() => engine.restructure());
    expect(seen[seen.length - 1].view).toBe(engine.view);
    expect(seen[seen.length - 1].view.rev).toBe(1);

    view.unmount();
    await flushMicrotasks();
    expect(fakes.order).toEqual(["engine", "clock"]);
  });
});
