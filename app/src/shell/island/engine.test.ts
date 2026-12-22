import { afterEach, describe, expect, it, vi } from "vitest";
import { formatSpeed } from "../../domain/format";
import { createClock } from "../../lib/island/clock";
import type { Clock, Face, IslandView } from "../../lib/island/types";
import type {
  Activities,
  AlertActivity,
  EndedActivity,
  GameActivity,
  IslandEngine,
  LaunchActivity,
  TaskActivity,
} from "./activity";
import { ALERT_HOLD_MS, createIslandEngine, DONE_HOLD_MS, RECENT_TTL_MS } from "./engine";

// 平滑后的进度用弹簧或补间追目标，推这么久足够停稳
const SETTLE_MS = 3000;

const EMPTY: Activities = { launches: [], games: [], ended: [], alerts: [], tasks: [], queued: 0, finished: new Set() };

function acts(part: Partial<Activities>): Activities {
  return { ...EMPTY, ...part };
}

function launch(id: string, progress = 0.3, label = "准备中", labelSet: readonly string[] = ["准备中", "正在校验文件"]): LaunchActivity {
  return { sessionId: id, instanceId: `inst-${id}`, title: `实例 ${id}`, label, labelSet, progress };
}

function game(id: string, since = 0): GameActivity {
  return { sessionId: id, instanceId: `inst-${id}`, title: `实例 ${id}`, label: "游戏中", since };
}

function alert(id: string): AlertActivity {
  return { sessionId: id, instanceId: `inst-${id}`, title: `实例 ${id}`, label: "已崩溃" };
}

function ended(id: string, elapsedMs: number | null = 60_000): EndedActivity {
  return { sessionId: id, instanceId: `inst-${id}`, title: `实例 ${id}`, label: "已结束", elapsedMs };
}

function task(id: string, progress: number | null = 0.4, speed: number | null = 2 * 1024 * 1024): TaskActivity {
  return { taskId: id, title: `任务 ${id}`, icon: "download", label: "下载中", doneLabel: "已完成", progress, speed };
}

interface Harness {
  readonly clock: Clock;
  readonly engine: IslandEngine;
  readonly dismissed: string[];
  readonly causes: string[];
  readonly emits: Array<{ view: IslandView; prev: IslandView }>;
  setWall(ms: number): void;
  setReduced(on: boolean): void;
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
});

function setup(wall = 0): Harness {
  const clock = createClock({ manual: true });
  let wallNow = wall;
  const dismissed: string[] = [];
  let reduced = false;
  const engine = createIslandEngine({ clock, now: () => wallNow, dismiss: (id) => dismissed.push(id), reduced: () => reduced });
  const causes: string[] = [];
  const emits: Array<{ view: IslandView; prev: IslandView }> = [];
  engine.on((view, prev, cause) => {
    causes.push(cause.type);
    emits.push({ view, prev });
  });
  cleanups.push(() => {
    engine.dispose();
    clock.dispose();
  });
  return {
    clock,
    engine,
    dismissed,
    causes,
    emits,
    setWall: (ms) => {
      wallNow = ms;
    },
    setReduced: (on) => {
      reduced = on;
    },
  };
}

function must(face: Face | null): Face {
  if (face === null) throw new Error("期望这里有一面，实际为 null");
  return face;
}

function keys(view: IslandView): { layout: string; main: string | null; under: string | null; side: string | null } {
  return { layout: view.layout, main: view.main?.key ?? null, under: view.under?.key ?? null, side: view.side?.key ?? null };
}

describe("状态岛定级引擎：分组与主副岛", () => {
  it("建立时视图为空", () => {
    const { engine } = setup();
    expect(keys(engine.view)).toEqual({ layout: "none", main: null, under: null, side: null });
    expect(engine.view.panel).toEqual([]);
    expect(engine.view.recentCount).toBe(0);
  });

  it("一局在玩是单岛，游戏面读墙上时钟算时长", () => {
    const h = setup(10_000);
    h.engine.ingest(acts({ games: [game("s1", 10_000)] }));
    const main = must(h.engine.view.main);
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "game:s1", under: null, side: null });
    expect(main.kind).toBe("game");
    expect(main.group).toBe("games");
    expect(main.tone).toBe("running");
    expect(main.compact).toBe(false);
    expect(main.more).toBe(0);
    expect(main.sessionId).toBe("s1");
    expect(main.inst).toEqual({ id: "inst-s1", name: "实例 s1" });
    expect(main.title).toBe("实例 s1");
    expect(main.percent()).toBeNull();
    expect(main.progress()).toBeNull();
    h.setWall(10_000 + 65_000);
    expect(main.clock()).toBe("01:05");
  });

  it("两局在玩合成一面，焦点是最近进入运行的一局，more 为 1；面板各占一行", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1", 0), game("s2", 5_000)] }));
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "game:s2", under: null, side: null });
    expect(must(view.main).more).toBe(1);
    expect(view.panel.map((r) => r.key).sort()).toEqual(["game:s1", "game:s2"]);
    for (const row of view.panel) {
      expect(row.section).toBe("now");
      expect(row.more).toBe(0);
      expect(row.compact).toBe(false);
    }
  });

  it("游戏中新建任务变双岛：任务占主岛，游戏去副岛且 compact 为 true，游戏的 key 不变", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1")] }));
    h.engine.ingest(acts({ games: [game("s1")], tasks: [task("t1")] }));
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "dual", main: "task:t1", under: null, side: "game:s1" });
    const main = must(view.main);
    expect(main.kind).toBe("task");
    expect(main.tone).toBe("accent");
    expect(main.icon).toBe("download");
    expect(main.taskId).toBe("t1");
    expect(main.compact).toBe(false);
    expect(must(view.side).compact).toBe(true);
    expect(h.causes.at(-1)).toBe("task-add");
  });

  it("下载中再启动一局：启动占主岛；进入游戏后下载回主岛、游戏去副岛", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "task:t1", under: null, side: null });

    h.engine.ingest(acts({ tasks: [task("t1")], launches: [launch("s1")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "dual", main: "launch:s1", under: null, side: "task:t1" });
    expect(must(h.engine.view.main).tone).toBe("loading");
    expect(must(h.engine.view.side).compact).toBe(true);
    expect(h.causes.at(-1)).toBe("launch");

    h.engine.ingest(acts({ tasks: [task("t1")], games: [game("s1")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "dual", main: "task:t1", under: null, side: "game:s1" });
    expect(must(h.engine.view.main).compact).toBe(false);
    expect(must(h.engine.view.side).compact).toBe(true);
    expect(h.causes.at(-1)).toBe("running");
  });

  it("任务组出现时定下先后：已有启动时新出现的任务排在前面", () => {
    const h = setup();
    h.engine.ingest(acts({ launches: [launch("s1")] }));
    h.engine.ingest(acts({ launches: [launch("s1")], tasks: [task("t1")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "dual", main: "task:t1", under: null, side: "launch:s1" });
  });

  it("第三组只进面板：启动、下载、游戏同时存在时游戏不上岛", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("g1")] }));
    h.engine.ingest(acts({ games: [game("g1")], tasks: [task("t1")] }));
    h.engine.ingest(acts({ games: [game("g1")], tasks: [task("t1")], launches: [launch("s2")] }));
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "dual", main: "launch:s2", under: null, side: "task:t1" });
    expect(view.panel.map((r) => r.key)).toEqual(["launch:s2", "task:t1", "game:g1"]);
    expect(view.panel.every((r) => r.section === "now")).toBe(true);
  });

  it("任务面的 more 是其余进行中的加排队的数量，焦点是最近开始的", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1"), task("t2")], queued: 3 }));
    const main = must(h.engine.view.main);
    expect(main.key).toBe("task:t2");
    expect(main.more).toBe(4);
  });

  it("只有排队的数量变化时，more 跟着变，起因是 task-queue", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1"), task("t2")], queued: 3 }));
    h.engine.ingest(acts({ tasks: [task("t1"), task("t2")], queued: 1 }));
    expect(must(h.engine.view.main).more).toBe(2);
    expect(h.causes.at(-1)).toBe("task-queue");
  });

  it("已结束的会话在没有别的局时显示为 ended 面", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1")] }));
    h.engine.ingest(acts({ ended: [ended("s1", 125_000)] }));
    const main = must(h.engine.view.main);
    expect(main.key).toBe("ended:s1");
    expect(main.kind).toBe("ended");
    expect(main.tone).toBe("neutral");
    expect(main.clock()).toBe("02:05");
    h.engine.ingest(EMPTY);
    expect(h.engine.view.layout).toBe("none");
  });

  it("两局在玩时一局结束：岛上仍是在玩那局，面板保留结束那局的 ended 行，排在运行中之后", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1", 0), game("s2", 5_000)] }));
    h.engine.ingest(acts({ games: [game("s1", 0)], ended: [ended("s2", 30_000)] }));

    let view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "game:s1", under: null, side: null });
    expect(must(view.main).more).toBe(0);
    expect(view.panel.map((r) => r.key)).toEqual(["game:s1", "ended:s2"]);
    const endedRow = view.panel[1];
    expect(endedRow.kind).toBe("ended");
    expect(endedRow.section).toBe("now");
    expect(endedRow.state).toBe("active");
    expect(endedRow.sessionId).toBe("s2");
    expect(endedRow.clock()).toBe("00:30");
    expect(h.causes.at(-1)).toBe("exit");

    // 状态容器放走它之后才少这一行
    h.engine.ingest(acts({ games: [game("s1", 0)] }));
    view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "game:s1", under: null, side: null });
    expect(view.panel.map((r) => r.key)).toEqual(["game:s1"]);
    expect(h.causes.at(-1)).toBe("ended-end");
  });

  it("只有一局时它结束后岛上与面板都是 ended 面", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1")] }));
    h.engine.ingest(acts({ ended: [ended("s1")] }));
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "ended:s1", under: null, side: null });
    expect(view.panel.map((r) => r.key)).toEqual(["ended:s1"]);
    expect(view.panel[0].section).toBe("now");
  });
});

describe("状态岛定级引擎：警报与「刚刚」", () => {
  it("崩溃时警报盖住主岛、原来的面在 under；5 秒后降为「刚刚」、主岛翻回", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")] }));
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s2")] }));

    let view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "alert:s2", under: "game:s1", side: null });
    const main = must(view.main);
    expect(main.kind).toBe("alert");
    expect(main.group).toBe("alert");
    expect(main.tone).toBe("danger");
    expect(main.hold).toBe(ALERT_HOLD_MS);
    expect(main.remain()).toBe(ALERT_HOLD_MS);
    expect(view.recentCount).toBe(0);
    expect(view.panel[0]?.key).toBe("alert:s2");
    expect(h.causes.at(-1)).toBe("crash");

    h.clock.step(1000);
    expect(main.remain()).toBe(ALERT_HOLD_MS - 1000);

    h.clock.step(ALERT_HOLD_MS - 1000 - 10);
    expect(h.engine.view.main?.key).toBe("alert:s2");

    h.clock.step(10);
    view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "game:s1", under: null, side: null });
    expect(view.recentCount).toBe(1);
    const recentRow = view.panel.find((r) => r.key === "recent:s2");
    expect(recentRow?.section).toBe("recent");
    expect(recentRow?.kind).toBe("recent");
    expect(h.causes.at(-1)).toBe("alert-end");
    expect(h.dismissed).toEqual([]);
  });

  it("警报加两组是双岛：主岛警报、stack[0] 在 under、副岛照旧", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")], tasks: [task("t1")] }));
    h.engine.ingest(acts({ games: [game("s1")], tasks: [task("t1")], alerts: [alert("s2")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "dual", main: "alert:s2", under: "task:t1", side: "game:s1" });
  });

  it("保持期间再崩一局，旧的立即降级", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2"), game("s3")] }));
    h.engine.ingest(acts({ games: [game("s1"), game("s2")], alerts: [alert("s3")] }));
    h.clock.step(1000);
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s3"), alert("s2")] }));

    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "alert:s2", under: "game:s1", side: null });
    expect(view.recentCount).toBe(1);
    expect(view.panel.find((r) => r.key === "recent:s3")?.section).toBe("recent");
    expect(h.causes.at(-1)).toBe("crash");

    // 被顶下的那条从崩溃这一刻起算存活时间，不等自己原来的保持到期
    h.clock.step(RECENT_TTL_MS - 10);
    expect(h.dismissed).not.toContain("s3");
    h.clock.step(10);
    expect(h.dismissed).toContain("s3");
  });

  it("「刚刚」存活 20 秒，到期调 dismiss；外层收起后它跟着消失", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")] }));
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s2")] }));
    h.clock.step(ALERT_HOLD_MS);
    expect(h.engine.view.recentCount).toBe(1);

    h.clock.step(RECENT_TTL_MS - 10);
    expect(h.dismissed).toEqual([]);
    h.clock.step(10);
    expect(h.dismissed).toEqual(["s2"]);

    h.engine.ingest(acts({ games: [game("s1")] }));
    expect(h.engine.view.recentCount).toBe(0);
    expect(h.engine.view.panel.map((r) => r.key)).toEqual(["game:s1"]);
  });

  it("面板开着时不倒计时，关上后看过的被 dismiss", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")] }));
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s2")] }));
    h.clock.step(ALERT_HOLD_MS);
    expect(h.engine.view.recentCount).toBe(1);

    h.engine.setPanelOpen(true);
    h.clock.step(RECENT_TTL_MS * 3);
    expect(h.dismissed).toEqual([]);
    expect(h.engine.view.recentCount).toBe(1);

    h.engine.setPanelOpen(false);
    expect(h.dismissed).toEqual(["s2"]);
  });

  it("会话从 alerts 里消失时，警报跟着去掉、主岛翻回", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")] }));
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s2")] }));
    h.engine.ingest(acts({ games: [game("s1")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "game:s1", under: null, side: null });
    expect(h.engine.view.recentCount).toBe(0);
    h.clock.step(ALERT_HOLD_MS + RECENT_TTL_MS);
    expect(h.dismissed).toEqual([]);
  });

  it("什么都没有时最新的「刚刚」占主岛", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")] }));
    h.engine.ingest(acts({ games: [game("s2")], alerts: [alert("s1")] }));
    // 唯一的组没了，警报下面没有可盖的面
    h.engine.ingest(acts({ alerts: [alert("s1"), alert("s2")] }));
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "alert:s2", under: null, side: null });

    h.clock.step(ALERT_HOLD_MS);
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "recent:s2", under: null, side: null });
    const main = must(view.main);
    expect(main.kind).toBe("recent");
    expect(main.group).toBe("recent");
    expect(main.tone).toBe("neutral");
    expect(main.hold).toBe(RECENT_TTL_MS);
    expect(view.recentCount).toBe(2);
    expect(view.panel.map((r) => r.key)).toEqual(["recent:s2", "recent:s1"]);
  });

  it("引擎建立时已有的失败会话直接算「刚刚」，不当警报", () => {
    const h = setup();
    h.engine.ingest(acts({ alerts: [alert("s1")] }));
    const view = h.engine.view;
    expect(keys(view)).toEqual({ layout: "single", main: "recent:s1", under: null, side: null });
    expect(view.recentCount).toBe(1);
    h.clock.step(RECENT_TTL_MS);
    expect(h.dismissed).toEqual(["s1"]);
  });
});

describe("状态岛定级引擎：任务完成", () => {
  it("焦点任务完成换成 done 面，保持 1.6 秒后整组消失", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1", 0.5)] }));
    h.engine.ingest(acts({ finished: new Set(["t1"]) }));

    const main = must(h.engine.view.main);
    expect(main.key).toBe("done:t1");
    expect(main.kind).toBe("done");
    expect(main.group).toBe("task");
    expect(main.tone).toBe("accent");
    // 完成的那一面写「已完成」，不沿用完成前最后一个阶段名
    expect(main.label).toBe("已完成");
    expect(main.progress()).toBe(1);
    expect(main.hold).toBe(DONE_HOLD_MS);
    expect(h.causes.at(-1)).toBe("task-done");

    h.clock.step(DONE_HOLD_MS - 10);
    expect(h.engine.view.main?.key).toBe("done:t1");
    h.clock.step(10);
    expect(keys(h.engine.view)).toEqual({ layout: "none", main: null, under: null, side: null });
    expect(h.causes.at(-1)).toBe("task-end");
  });

  it("保持结束后有别的进行中任务就接着显示", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1"), task("t2")] }));
    expect(h.engine.view.main?.key).toBe("task:t2");
    h.engine.ingest(acts({ tasks: [task("t1")], finished: new Set(["t2"]) }));
    expect(h.engine.view.main?.key).toBe("done:t2");

    h.clock.step(DONE_HOLD_MS);
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "task:t1", under: null, side: null });
    expect(h.causes.at(-1)).toBe("task-next");
  });
});

describe("状态岛定级引擎：进度与连续量", () => {
  it("启动百分比封顶 99%，任务不封顶", () => {
    const h = setup();
    h.engine.ingest(acts({ launches: [launch("s1", 0.2)], tasks: [task("t1", 0.2)] }));
    h.clock.step(SETTLE_MS);
    h.engine.ingest(acts({ launches: [launch("s1", 1)], tasks: [task("t1", 1)] }));
    h.clock.step(SETTLE_MS);
    const view = h.engine.view;
    const launchFace = view.main?.kind === "launch" ? must(view.main) : must(view.side);
    const taskFace = view.main?.kind === "task" ? must(view.main) : must(view.side);
    expect(launchFace.key).toBe("launch:s1");
    expect(taskFace.key).toBe("task:t1");
    expect(launchFace.percent()).toBe("99%");
    expect(taskFace.percent()).toBe("100%");
    expect(taskFace.progress()).toBeCloseTo(1, 3);
  });

  it("进度用补间追上去，不直接跳", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1", 0)] }));
    h.clock.step(SETTLE_MS);
    const main = must(h.engine.view.main);
    expect(main.progress()).toBe(0);
    h.engine.ingest(acts({ tasks: [task("t1", 0.8)] }));
    h.clock.step(16);
    const mid = main.progress();
    if (mid === null) throw new Error("进度不应为 null");
    expect(mid).toBeGreaterThan(0);
    expect(mid).toBeLessThan(0.8);
    h.clock.step(SETTLE_MS);
    expect(main.progress()).toBeCloseTo(0.8, 3);
    expect(main.percent()).toBe("80%");
  });

  it("减少动画时进度直接取新值，不经弹簧", () => {
    const h = setup();
    h.setReduced(true);
    h.engine.ingest(acts({ tasks: [task("t1", 0)] }));
    const main = must(h.engine.view.main);
    h.engine.ingest(acts({ tasks: [task("t1", 0.8)] }));
    expect(main.progress()).toBe(0.8);
    expect(main.percent()).toBe("80%");
  });

  it("进度未知时 percent 与 progress 为 null", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1", null)] }));
    const main = must(h.engine.view.main);
    expect(main.progress()).toBeNull();
    expect(main.percent()).toBeNull();
    h.clock.step(SETTLE_MS);
    expect(main.progress()).toBeNull();
    expect(main.percent()).toBeNull();
  });

  it("只是进度与速度在变不发结构变化，面读的是最新快照，key 不变", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1")], tasks: [task("t1", 0.1, 1024 * 1024)] }));
    const before = h.engine.view;
    const emitted = h.emits.length;
    const main = must(before.main);
    expect(main.speed()).toBe(formatSpeed(1024 * 1024));
    const requestFrame = vi.spyOn(h.clock, "requestFrame");

    h.engine.ingest(acts({ games: [game("s1")], tasks: [task("t1", 0.6, 5 * 1024 * 1024)] }));

    expect(h.emits.length).toBe(emitted);
    expect(h.engine.view.rev).toBe(before.rev);
    expect(h.engine.view.main?.key).toBe("task:t1");
    expect(h.engine.view.side?.key).toBe("game:s1");
    expect(main.speed()).toBe(formatSpeed(5 * 1024 * 1024));
    expect(requestFrame).toHaveBeenCalled();
  });

  it("不是下载的任务速度为 null 时 speed() 返回 null，不格式化成 0", () => {
    const h = setup();
    h.engine.ingest(acts({ tasks: [task("t1", 0.5, null)] }));
    const main = must(h.engine.view.main);
    expect(main.speed()).toBeNull();
    expect(h.engine.view.panel[0]?.speed()).toBeNull();
  });

  it("结构变化时 rev 加一、prev 是上一个视图；身份不变的面 key 不变", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1")] }));
    const first = h.engine.view;
    h.engine.ingest(acts({ games: [game("s1")], tasks: [task("t1")] }));
    const last = h.emits.at(-1);
    if (last === undefined) throw new Error("应当发过一次结构变化");
    expect(last.prev).toBe(first);
    expect(last.view).toBe(h.engine.view);
    expect(last.view.rev).toBe(first.rev + 1);
    expect(first.main?.key).toBe("game:s1");
    expect(last.view.side?.key).toBe("game:s1");
  });
});

describe("状态岛定级引擎：留宽用的 labelSet", () => {
  it("启动面与它的面板行读最新快照里的 labelSet，其余种类的面为 null", () => {
    const h = setup();
    h.engine.ingest(acts({ launches: [launch("s1", 0.3, "准备中", ["准备中", "正在校验文件"])], tasks: [task("t1")] }));
    h.engine.ingest(
      acts({ launches: [launch("s1", 0.3, "准备中", ["准备中", "正在校验文件"])], tasks: [task("t1")], games: [game("g1")] }),
    );
    const view = h.engine.view;
    const launchFace = view.main?.kind === "launch" ? must(view.main) : must(view.side);
    const launchRow = view.panel.find((r) => r.key === "launch:s1");
    if (launchRow === undefined) throw new Error("面板里应当有启动这一行");
    expect(launchFace.labelSet).toEqual(["准备中", "正在校验文件"]);
    expect(launchRow.labelSet).toEqual(["准备中", "正在校验文件"]);

    // 只换阶段不算结构变化，面不重建，留宽读到的是新的那份
    h.engine.ingest(
      acts({
        launches: [launch("s1", 0.5, "正在下载资源", ["准备中", "正在下载资源", "正在校验文件"])],
        tasks: [task("t1")],
        games: [game("g1")],
      }),
    );
    expect(h.engine.view).toBe(view);
    expect(launchFace.label).toBe("正在下载资源");
    expect(launchFace.labelSet).toEqual(["准备中", "正在下载资源", "正在校验文件"]);
    expect(launchRow.labelSet).toEqual(["准备中", "正在下载资源", "正在校验文件"]);

    for (const row of view.panel.filter((r) => r.kind !== "launch")) expect(row.labelSet).toBeNull();
  });

  it("游戏、已结束、警报、「刚刚」、完成面的 labelSet 都是 null", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("s1"), game("s2")], tasks: [task("t1")] }));
    h.engine.ingest(acts({ games: [game("s1")], alerts: [alert("s2")], finished: new Set(["t1"]) }));
    const view = h.engine.view;
    expect(must(view.main).kind).toBe("alert");
    expect(must(view.main).labelSet).toBeNull();
    expect(must(view.under).labelSet).toBeNull();
    for (const row of view.panel) expect(row.labelSet).toBeNull();

    h.clock.step(ALERT_HOLD_MS);
    h.engine.ingest(acts({ ended: [ended("s1")], alerts: [alert("s2")] }));
    const after = h.engine.view;
    expect(after.panel.map((r) => r.kind).sort()).toEqual(["ended", "recent"]);
    for (const row of after.panel) expect(row.labelSet).toBeNull();
  });
});

describe("状态岛定级引擎：第一次送入快照", () => {
  it("带来启动时按 launch 发、prev 是建立时的空视图，不发 reset", () => {
    const h = setup();
    const initial = h.engine.view;
    h.engine.ingest(acts({ launches: [launch("s1")] }));
    expect(h.causes).toEqual(["launch"]);
    expect(h.emits[0]?.prev).toBe(initial);
    expect(h.engine.view.rev).toBe(initial.rev + 1);
  });

  it("带来游戏时按 running 发，带来任务时按 task-add 发", () => {
    const g = setup();
    g.engine.ingest(acts({ games: [game("s1")] }));
    expect(g.causes).toEqual(["running"]);

    const t = setup();
    t.engine.ingest(acts({ tasks: [task("t1")] }));
    expect(t.causes).toEqual(["task-add"]);
  });

  it("同时带来几组时取优先的那个起因", () => {
    const h = setup();
    h.engine.ingest(acts({ games: [game("g1")], tasks: [task("t1")], launches: [launch("s1")] }));
    expect(h.causes).toEqual(["launch"]);
  });

  it("只有建立时就在的失败会话时按 alert-end 发，它直接是「刚刚」", () => {
    const h = setup();
    h.engine.ingest(acts({ alerts: [alert("s1")] }));
    expect(h.causes).toEqual(["alert-end"]);
    expect(keys(h.engine.view)).toEqual({ layout: "single", main: "recent:s1", under: null, side: null });
  });

  it("第一次送入的是空快照时不发变化", () => {
    const h = setup();
    h.engine.ingest(EMPTY);
    expect(h.causes).toEqual([]);
    expect(h.engine.view.rev).toBe(0);
  });
});
