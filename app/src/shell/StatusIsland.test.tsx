// @vitest-environment jsdom
// @module-tag heavy-page
import { MotionConfig, visualElementStore } from "framer-motion";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, Profiler } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { CONFIRM_COPY, failureCopy, LAUNCH_COPY, PHASE_LABEL, SESSION_COPY, STOPPED_LABEL } from "../copy/flows";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { IpcError } from "../ipc/errors";
import { GAME_EXIT_EVENT, GAME_LOG_EVENT, LAUNCH_PHASE_EVENT } from "../ipc/launch";
import { formatSpeed } from "../domain/format";
import { BREATH_DELAY_VAR } from "../launch/breath";
import { fade } from "../lib/motion";
import { feedSpeed, publishSpeed, SPEED_REFRESH_MS, startSpeed } from "../lib/progress-display";
import { springTrack } from "../lib/slide";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { focusSession } from "../state/selectors";
import { startSession, type SessionState } from "../state/session";
import { render, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { emulateFocusFixup } from "../test/focus-fixup";
import { bootOverrides, callsOf, cancelledError, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../test/launcher";
import { ISLAND_COPY } from "../copy/shell";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import popoverStyles from "../ui/Popover.module.css";
import {
  detailLayoutKey,
  downloadStageNote,
  islandLayoutKey,
  islandSecond,
  islandSecondText,
  islandSlot,
  islandTone,
  listLayoutKey,
  loadingFinished,
  LOG_LINES,
  stageNote,
  stageState,
  StatusIsland,
  type IslandSecond,
} from "./StatusIsland";
import styles from "./StatusIsland.module.css";
import type { Tier } from "./tier";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 状态岛里不单独导出的部件按它们必定画出的子部件计数：收起的胶囊与详情头各画一个等距方块，详情的动作行全是按钮
const renders = vi.hoisted(() => ({ InstanceBlock: 0, Button: 0 }));
vi.mock("../art/iso/InstanceBlock", async (orig) => {
  const mod = await orig<typeof import("../art/iso/InstanceBlock")>();
  return {
    ...mod,
    InstanceBlock: (props: Parameters<typeof mod.InstanceBlock>[0]) => {
      renders.InstanceBlock += 1;
      return mod.InstanceBlock(props);
    },
  };
});
vi.mock("../ui/Button", async (orig) => {
  const mod = await orig<typeof import("../ui/Button")>();
  return {
    ...mod,
    Button: (props: Parameters<typeof mod.Button>[0]) => {
      renders.Button += 1;
      return mod.Button(props);
    },
  };
});

// 开着的浮层收到的布局键：形变本身在 jsdom 里测不了，只核对状态岛把哪个键交给了 Popover；渲染照常交给真实现
const popoverKeys = vi.hoisted(() => [] as (string | number | undefined)[]);
vi.mock("../ui/Popover", async (orig) => {
  const mod = await orig<typeof import("../ui/Popover")>();
  return {
    ...mod,
    Popover: (props: Parameters<typeof mod.Popover>[0]) => {
      if (props.open) popoverKeys.push(props.layoutKey);
      return mod.Popover(props);
    },
  };
});

// 让位挂到了哪些容器上、各走哪条弹簧：jsdom 不做布局，让位本身在这里测不了，只核对它挂对了地方；挂载照常交给真实现
const reflowed = vi.hoisted(() => new Map<Element, string>());
vi.mock("../lib/reflow", async (orig) => {
  const mod = await orig<typeof import("../lib/reflow")>();
  const { spyUseReflow } = await import("../test/reflow-spy");
  return {
    ...mod,
    useReflow: spyUseReflow(mod, (el, spring) => {
      reflowed.set(el, spring);
    }),
  };
});

const T0 = 1_700_000_000_000;

function session(patch: Partial<SessionState>): SessionState {
  return { ...startSession("生存", "launch-1", { uuid: "u", name: "Steve", kind: "microsoft" }, T0, null), ...patch };
}

describe("状态岛收起态的第二段", () => {
  it("加载阶段：regular 档写阶段名与百分比，封顶 99%", () => {
    const s = session({ phase: "downloading", stageIndex: 4, progress: 0.995 });
    expect(islandSecond(s, "regular", T0, false)).toEqual({ label: PHASE_LABEL.downloading, value: "99%" });
  });

  it("加载阶段：compact 档只留百分比", () => {
    const s = session({ phase: "preparing", progress: 0.37 });
    expect(islandSecond(s, "compact", T0, false)).toEqual({ label: null, value: "37%" });
  });

  it("运行中：regular 写「已运行」加计时，计时进数字槽；compact 只留计时", () => {
    const s = session({ phase: "running", runningSince: T0, stageIndex: 8, progress: 1 });
    const regular = islandSecond(s, "regular", T0 + 65_000, false);
    expect(regular).toEqual({ label: SESSION_COPY.runningLabel, value: "01:05" });
    // 读屏读到的整句与详情头的「已运行 mm:ss」一字不差
    expect(islandSecondText(regular)).toBe(SESSION_COPY.running(65_000));
    expect(islandSecond(s, "compact", T0 + 65_000, false)).toEqual({ label: null, value: "01:05" });
  });

  it("数字槽用等宽数字：计时的宽度只随位数变", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\.value\s*\{[^}]*font-variant-numeric:\s*tabular-nums/);
  });

  it("正在结束盖过加载与运行的显示", () => {
    expect(islandSecond(session({ phase: "launching", progress: 0.9 }), "wide", T0, true)).toEqual({ label: SESSION_COPY.stopping, value: null });
  });

  it("已结束按原因写，compact 用短格式", () => {
    const cancelled = session({ phase: "stopped", stopReason: "cancelled" });
    expect(islandSecond(cancelled, "regular", T0, false).label).toBe(STOPPED_LABEL.cancelled);
    expect(islandSecond(cancelled, "compact", T0, false).label).toBe(ISLAND_COPY.shortCancelled);
    const exited = session({ phase: "stopped", stopReason: "exited", runningSince: T0 });
    expect(islandSecond(exited, "regular", T0, false).label).toBe(STOPPED_LABEL.exited);
    expect(islandSecond(exited, "compact", T0, false).label).toBe(ISLAND_COPY.shortEnded);
  });

  it("运行中缺运行起点是状态坏了，直接抛错", () => {
    expect(() => islandSecond(session({ phase: "running" }), "regular", T0, false)).toThrow("运行起点");
  });

  it("色调：加载、运行、失败与崩溃、已结束", () => {
    expect(islandTone(session({ phase: "launching" }))).toBe("loading");
    expect(islandTone(session({ phase: "running" }))).toBe("running");
    expect(islandTone(session({ phase: "failed" }))).toBe("danger");
    expect(islandTone(session({ phase: "crashed" }))).toBe("danger");
    expect(islandTone(session({ phase: "stopped" }))).toBe("neutral");
  });
});

describe("胶囊的布局依赖", () => {
  const ALL_TIERS: Tier[] = ["compact", "regular", "wide"];
  const runningSession = session({ phase: "running", runningSince: T0, stageIndex: 8, progress: 1 });

  function keyAt(s: SessionState, tier: Tier, elapsedMs: number, stopping = false): string {
    return islandLayoutKey(s, tier, "生存", islandSlot(s, tier, T0 + elapsedMs, stopping), 0);
  }

  it.each(ALL_TIERS)("%s 档运行中：计时位数不变的任意两秒 layoutKey 相同", (tier) => {
    const edges = [0, 1, 9, 10, 59, 60, 61, 599, 600, 3598, 3599];
    const random = Array.from({ length: 40 }, () => Math.floor(Math.random() * 3600));
    const keys = new Set([...edges, ...random].map((s) => keyAt(runningSession, tier, s * 1000)));
    expect(keys.size).toBe(1);
  });

  it.each(ALL_TIERS)("%s 档运行中：计时多出一位才换 layoutKey", (tier) => {
    const minutes = keyAt(runningSession, tier, 3_599_000);
    const hours = keyAt(runningSession, tier, 3_600_000);
    expect(hours).not.toBe(minutes);
    expect(keyAt(runningSession, tier, 35_999_000)).toBe(hours);
    expect(keyAt(runningSession, tier, 36_000_000)).not.toBe(hours);
  });

  it.each(ALL_TIERS)("%s 档：三个加载阶段共用一个槽、layoutKey 相同；加载、运行、已结束、失败、崩溃两两不同", (tier) => {
    const loading: Partial<SessionState>[] = [
      { phase: "preparing", progress: 0.1 },
      { phase: "downloading", stageIndex: 4, progress: 0.4 },
      { phase: "launching", stageIndex: 6, progress: 0.9 },
    ];
    expect(new Set(loading.map((patch) => keyAt(session(patch), tier, 0))).size).toBe(1);
    const kinds: Partial<SessionState>[] = [
      loading[0],
      { phase: "running", runningSince: T0 },
      { phase: "stopped", stopReason: "exited", runningSince: T0 },
      { phase: "failed" },
      { phase: "crashed", runningSince: T0 },
    ];
    expect(new Set(kinds.map((patch) => keyAt(session(patch), tier, 0))).size).toBe(kinds.length);
  });

  it("regular 与 wide 档点了结束不换 layoutKey（「正在结束…」已在槽里）；compact 档才换；换档位时换", () => {
    const loadingSession = session({ phase: "downloading", stageIndex: 4, progress: 0.4 });
    for (const tier of ["regular", "wide"] as const) {
      expect(keyAt(runningSession, tier, 5000, true)).toBe(keyAt(runningSession, tier, 5000));
      expect(keyAt(loadingSession, tier, 0, true)).toBe(keyAt(loadingSession, tier, 0));
    }
    expect(keyAt(runningSession, "compact", 5000, true)).not.toBe(keyAt(runningSession, "compact", 5000));
    expect(keyAt(loadingSession, "compact", 0, true)).not.toBe(keyAt(loadingSession, "compact", 0));
    expect(keyAt(runningSession, "wide", 5000)).not.toBe(keyAt(runningSession, "regular", 5000));
  });

  it.each(ALL_TIERS)("%s 档加载中：百分比怎么走都不换 layoutKey（按 99% 占位）", (tier) => {
    const at = (progress: number) => keyAt(session({ phase: "downloading", stageIndex: 4, progress }), tier, 0);
    const edges = [0, 0.004, 0.09, 0.1, 0.5, 0.99, 0.995, 1];
    const random = Array.from({ length: 30 }, () => Math.random());
    expect(new Set([...edges, ...random].map(at)).size).toBe(1);
  });
});

describe("第二段的槽", () => {
  const ALL_TIERS: Tier[] = ["compact", "regular", "wide"];
  const patches: Partial<SessionState>[] = [
    { phase: "preparing", stageIndex: 1, progress: 0 },
    { phase: "preparing", stageIndex: 3, progress: 0.07 },
    { phase: "downloading", stageIndex: 4, progress: 0.42 },
    { phase: "launching", stageIndex: 7, progress: 0.995 },
    { phase: "running", runningSince: T0 },
    { phase: "stopped", stopReason: "cancelled" },
    { phase: "stopped", stopReason: "exited", runningSince: T0 },
    { phase: "failed" },
    { phase: "crashed", runningSince: T0 },
  ];
  // 运行计时取几处位数边界与随机秒数
  const elapsed = [0, 9_000, 65_000, 3_599_000, 3_600_000, 36_000_000, Math.floor(Math.random() * 40_000) * 1000];

  /** 显示的这一行能放进槽里：同一句文字的候选在，数字不比候选的占位长（数字等宽，位数不多就不宽）。 */
  function fits(shown: IslandSecond, slot: readonly IslandSecond[]): boolean {
    return slot.some((c) => c.label === shown.label && (c.value === null ? shown.value === null : shown.value !== null && shown.value.length <= c.value.length));
  }

  it("每种阶段、档位、计时与「正在结束」的组合：显示的那一行都放得进槽里", () => {
    for (const patch of patches)
      for (const tier of ALL_TIERS)
        for (const ms of elapsed)
          for (const stopping of [false, true]) {
            const s = session(patch);
            const shown = islandSecond(s, tier, T0 + ms, stopping);
            const slot = islandSlot(s, tier, T0 + ms, stopping);
            if (!fits(shown, slot)) throw new Error(`放不进槽：${JSON.stringify({ patch, tier, ms, stopping, shown, slot })}`);
          }
  });

  it("regular 与 wide 档：加载期间槽里是三个加载阶段与「正在结束…」，运行期间是计时与「正在结束…」", () => {
    const loading = session({ phase: "downloading", stageIndex: 4, progress: 0.42 });
    const running = session({ phase: "running", runningSince: T0 });
    for (const tier of ["regular", "wide"] as const) {
      expect(islandSlot(loading, tier, T0, false).map(islandSecondText)).toEqual([
        `${PHASE_LABEL.preparing} 99%`,
        `${PHASE_LABEL.downloading} 99%`,
        `${PHASE_LABEL.launching} 99%`,
        SESSION_COPY.stopping,
      ]);
      expect(islandSlot(running, tier, T0 + 65_000, false).map(islandSecondText)).toEqual([`${SESSION_COPY.runningLabel} 00:00`, SESSION_COPY.stopping]);
      expect(islandSlot(running, tier, T0 + 3_600_000, true).map(islandSecondText)).toEqual([`${SESSION_COPY.runningLabel} 0:00:00`, SESSION_COPY.stopping]);
    }
  });

  it("compact 档只占当前这一行，不为「正在结束…」多占宽；已结束、失败、崩溃各档都只占当前这一行", () => {
    expect(islandSlot(session({ phase: "launching", stageIndex: 6, progress: 0.9 }), "compact", T0, false)).toEqual([{ label: null, value: "99%" }]);
    expect(islandSlot(session({ phase: "running", runningSince: T0 }), "compact", T0 + 65_000, false)).toEqual([{ label: null, value: "00:00" }]);
    expect(islandSlot(session({ phase: "running", runningSince: T0 }), "compact", T0, true)).toEqual([{ label: SESSION_COPY.stopping, value: null }]);
    for (const tier of ALL_TIERS) {
      for (const patch of patches.slice(5)) {
        const s = session(patch);
        expect(islandSlot(s, tier, T0, false)).toEqual([islandSecond(s, tier, T0, false)]);
      }
    }
  });
});

describe("阶段清单", () => {
  it("当前阶段之前为完成、之后为未开始", () => {
    expect([0, 1, 2, 3, 4].map((i) => stageState(2, i, true))).toEqual(["done", "done", "now", "todo", "todo"]);
  });

  it("加载已结束（失败、取消）：停下的那一步是 halted，不再是进行中", () => {
    expect([0, 1, 2, 3, 4].map((i) => stageState(2, i, false))).toEqual(["done", "done", "halted", "todo", "todo"]);
    expect([0, 1, 2].map((i) => stageState(0, i, false))).toEqual(["halted", "todo", "todo"]);
  });

  it("下载阶段进行中写文件数与速度；数量未知时不写", () => {
    expect(downloadStageNote(session({ phase: "downloading", stageIndex: 4, download: { done: 12, total: 40, bytes: 0, totalBytes: null, speedBps: 2048 } }))).toBe("12/40 · 2.0 KB/s");
    expect(downloadStageNote(session({ phase: "downloading", stageIndex: 4, download: { done: 0, total: null, bytes: 0, totalBytes: null, speedBps: 0 } }))).toBeNull();
  });

  it("加载停在下载这一步（取消、失败）：只留文件数，不再写速度", () => {
    const download = { done: 7, total: 40, bytes: 0, totalBytes: null, speedBps: 4096 };
    expect(downloadStageNote(session({ phase: "stopped", stopReason: "cancelled", stageIndex: 4, download }))).toBe("7/40");
    expect(downloadStageNote(session({ phase: "failed", stageIndex: 4, download }))).toBe("7/40");
    expect(downloadStageNote(session({ phase: "downloading", stageIndex: 4, download }))).toBe("7/40 · 4.0 KB/s");
  });

  it("越过下载阶段且没有下载记录：写「无需下载」；还没到下载阶段不写", () => {
    expect(downloadStageNote(session({ stageIndex: 6, download: null }))).toBe(SESSION_COPY.noDownload);
    expect(downloadStageNote(session({ stageIndex: 2, download: null }))).toBeNull();
  });

  it("没有缺失文件时后端推的全零进度：在这一步和越过之后都写「无需下载」", () => {
    const empty = { done: 0, total: 0, bytes: 0, totalBytes: 0, speedBps: 0 };
    expect(downloadStageNote(session({ phase: "downloading", stageIndex: 4, download: empty }))).toBe(SESSION_COPY.noDownload);
    expect(downloadStageNote(session({ stageIndex: 6, download: empty }))).toBe(SESSION_COPY.noDownload);
    // 真下载过的那份越过下载阶段后不写
    expect(downloadStageNote(session({ stageIndex: 6, download: { done: 40, total: 40, bytes: 0, totalBytes: null, speedBps: 0 } }))).toBeNull();
  });

  it("有启动器提醒的阶段写「N 条提醒」，没有的不写；下载阶段先写下载进度", () => {
    const warned = session({ stageIndex: 6, download: null, stageWarnings: [0, 0, 2, 0, 1, 0, 0, 0, 0] });
    expect([0, 1, 2, 3, 4, 5].map((i) => stageNote(warned, i))).toEqual([null, null, "2 条提醒", null, SESSION_COPY.noDownload, null]);
    const quiet = session({ stageIndex: 5, download: { done: 3, total: 3, bytes: 0, totalBytes: null, speedBps: 0 }, stageWarnings: [0, 0, 0, 0, 4, 0, 0, 0, 0] });
    expect(stageNote(quiet, 4)).toBe("4 条提醒");
    expect(() => stageNote(session({ stageWarnings: [] }), 1)).toThrow("没有提醒计数");
  });
});

describe("详情浮层的布局键", () => {
  const ALL_STAGES = [true, false];

  it("进度、速度、阶段推进、提醒数、日志都不换键：三个加载阶段是同一套动作", () => {
    const loading: Partial<SessionState>[] = [
      { phase: "preparing", stageIndex: 0, progress: 0 },
      { phase: "preparing", stageIndex: 3, progress: 0.2, stageWarnings: [0, 0, 3, 0, 0, 0, 0, 0, 0] },
      { phase: "downloading", stageIndex: 4, progress: 0.42, download: { done: 3, total: 40, bytes: 0, totalBytes: null, speedBps: 9000 } },
      { phase: "launching", stageIndex: 7, progress: 0.91, logs: [{ at: T0, level: "info", source: "launcher", text: "x" }] },
    ];
    for (const stages of ALL_STAGES) expect(new Set(loading.map((patch) => detailLayoutKey(session(patch), stages))).size).toBe(1);
  });

  it("动作行换一套按钮时换键：加载、运行、已结束、崩溃、失败两两不同；失败时修复文案不同也不同", () => {
    const kinds: Partial<SessionState>[] = [
      { phase: "launching", stageIndex: 6 },
      { phase: "running", runningSince: T0 },
      { phase: "stopped", stopReason: "exited", runningSince: T0 },
      { phase: "crashed", runningSince: T0 },
      { phase: "failed", failure: { code: "account_relogin", params: {} } },
      { phase: "failed", failure: { code: "account_refresh_network", params: {} } },
    ];
    expect(new Set(kinds.map((patch) => detailLayoutKey(session(patch), false))).size).toBe(kinds.length);
  });

  it("阶段清单出没、换成另一次启动的清单时换键", () => {
    const s = session({ phase: "downloading", stageIndex: 4 });
    expect(detailLayoutKey(s, true)).not.toBe(detailLayoutKey(s, false));
    expect(detailLayoutKey({ ...s, taskId: "launch-2" }, true)).not.toBe(detailLayoutKey(s, true));
    // 不画清单时与哪一次启动无关
    expect(detailLayoutKey({ ...s, taskId: "launch-2" }, false)).toBe(detailLayoutKey(s, false));
  });

  it("失败会话缺失败码是状态坏了，直接抛错", () => {
    expect(() => detailLayoutKey(session({ phase: "failed" }), false)).toThrow("失败码");
  });
});

describe("会话列表的布局键", () => {
  const a = session({ phase: "running", runningSince: T0, stageIndex: 8, progress: 1 });
  const b = session({ instanceId: "创造", taskId: "launch-2", phase: "downloading", stageIndex: 4, progress: 0.4 });

  it("阶段文字、进度、计时、日志与行尾换一个动作按钮都在一行之内，不换键", () => {
    const base = listLayoutKey([a, b], 0);
    expect(listLayoutKey([{ ...a, runningSince: T0 - 60_000 }, { ...b, phase: "launching", stageIndex: 6, progress: 0.9, logs: [{ at: T0, level: "info", source: "launcher", text: "x" }] }], 0)).toBe(base);
    // 加载转运行（取消换成结束）、运行转崩溃（结束换成收起）、已结束：行高都不变
    expect(listLayoutKey([{ ...a, phase: "crashed" }, { ...b, phase: "running", runningSince: T0 }], 0)).toBe(base);
    expect(listLayoutKey([{ ...a, phase: "stopped", stopReason: "exited" }, b], 0)).toBe(base);
  });

  it("行的增删、顺序变了换键；退场的行淡完离开布局（settled 记一笔）时再换一次", () => {
    const base = listLayoutKey([a, b], 0);
    const variants = [listLayoutKey([a], 0), listLayoutKey([b, a], 0), listLayoutKey([a, b, { ...b, taskId: "launch-3", instanceId: "空岛" }], 0), listLayoutKey([a, b], 1)];
    expect(new Set([base, ...variants]).size).toBe(variants.length + 1);
  });
});

describe("收起时画哪一局", () => {
  /** 第 i 局：开局于 T0 + i 分钟，开局 10 秒后进入运行。 */
  function nth(i: number, patch: Partial<SessionState> = {}): SessionState {
    const startedAt = T0 + i * 60_000;
    return session({ instanceId: `实例${i}`, taskId: `launch-${i}`, startedAt, phase: "running", phaseSince: startedAt + 10_000, runningSince: startedAt + 10_000, stageIndex: 8, progress: 1, ...patch });
  }
  const focusOf = (sessions: SessionState[]) => focusSession({ sessions })?.taskId;

  it("正在加载的那一局优先：后开的在运行、开局之后才崩溃的，都排在它后面", () => {
    const loading = nth(1, { phase: "downloading", stageIndex: 4, progress: 0.4, runningSince: null });
    const crashedLater = nth(0, { phase: "crashed", phaseSince: T0 + 5 * 60_000 });
    expect(focusOf([crashedLater, loading, nth(2)])).toBe("launch-1");
  });

  it("开局之后才崩溃、还没收起的那一局排在运行中的前面，崩溃得晚的优先；最后一局开局之前就停着的崩溃卡不盖住它", () => {
    // 两局都在最后一局（第 2 局）开局之后崩溃：崩溃得晚的那一局
    const early = nth(0, { phase: "crashed", phaseSince: T0 + 3 * 60_000 });
    const late = nth(1, { phase: "crashed", phaseSince: T0 + 4 * 60_000 });
    expect(focusOf([early, late, nth(2)])).toBe("launch-1");
    // 崩溃卡在第 2 局开局之前就停着：点启动时已经看到过，画新开的那一局
    const seen = nth(0, { phase: "crashed", phaseSince: T0 + 60_000 });
    expect(focusOf([seen, nth(2)])).toBe("launch-2");
  });

  it("其余画最近开的那一局：运行中、已结束与失败都按开局先后取最后一条", () => {
    expect(focusOf([nth(0), nth(1)])).toBe("launch-1");
    expect(focusOf([nth(0), nth(1, { phase: "stopped", stopReason: "exited" })])).toBe("launch-1");
    expect(focusOf([nth(0), nth(1, { phase: "failed", failure: { code: "account_relogin", params: {} }, runningSince: null })])).toBe("launch-1");
    expect(focusOf([])).toBeUndefined();
  });
});

describe("加载走完的收尾", () => {
  const since = T0 + 4321;

  it("在这座岛上画过加载的那一局进入运行：完成项是这一局，完成时刻取运行起点", () => {
    const s = session({ phase: "running", runningSince: since, stageIndex: 8, progress: 1 });
    expect(loadingFinished(s, "launch-1")).toEqual([{ id: "launch-1", finishedAt: since }]);
  });

  it("找回的一局（这里没画过它的加载）、别的一局画过加载、还在加载、失败与结束：都没有要推满的", () => {
    const running = session({ phase: "running", runningSince: since, stageIndex: 8, progress: 1 });
    expect(loadingFinished(running, null)).toEqual([]);
    expect(loadingFinished(running, "launch-0")).toEqual([]);
    expect(loadingFinished(session({ phase: "launching", stageIndex: 7, progress: 0.91 }), "launch-1")).toEqual([]);
    expect(loadingFinished(session({ phase: "failed" }), "launch-1")).toEqual([]);
    expect(loadingFinished(session({ phase: "stopped", stopReason: "exited", runningSince: since }), "launch-1")).toEqual([]);
  });

  it("运行中缺运行起点是状态坏了，直接抛错", () => {
    expect(() => loadingFinished(session({ phase: "running" }), "launch-1")).toThrow("运行起点");
  });
});

describe("详情的日志区", () => {
  const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const block = (selector: string) => {
    const m = new RegExp(String.raw`(?:^|\n)${selector.replace(/[.[\]"=]/g, (c) => `\\${c}`)}\s*\{([^}]*)\}`).exec(css);
    if (m === null) throw new Error(`样式里没有 ${selector}`);
    return m[1];
  };

  it("固定按 LOG_LINES 行的行高加上下内边距取高度，不随行数长高", () => {
    const logs = block(".logs");
    expect(logs).toMatch(/box-sizing:\s*border-box/);
    expect(logs).toContain(`height: calc(${LOG_LINES} * var(--sk-lh-mono) + 2 * var(--sk-space-8))`);
    expect(logs).not.toMatch(/max-height/);
  });

  it("浮层宽度定在面板上；正文右内边距扣掉主体常驻的滚动条槽，下内边距是它与动作行的间距；动作行在底部那一层补齐左右与下沿的留白", () => {
    expect(block(".detailPanel")).toMatch(/width:\s*min\(340px, calc\(100vw - var\(--sk-space-32\)\)\);/);
    const detail = block(".detail");
    expect(detail).toMatch(/padding:\s*var\(--sk-space-16\) calc\(var\(--sk-space-16\) - var\(--sk-scrollbar-size\)\) var\(--sk-space-12\) var\(--sk-space-16\);/);
    expect(detail).not.toMatch(/(^|\s)width:/);
    expect(block(".actions")).toMatch(/padding:\s*0 var\(--sk-space-16\) var\(--sk-space-16\);/);
  });

  it("正文与动作行是退场项的定位基准：形变途中外层带 transform，退场项按它们量位置、也按它们摆", () => {
    expect(block(".detail")).toMatch(/position:\s*relative;/);
    expect(block(".actions")).toMatch(/position:\s*relative;/);
  });
});

const pendingLaunch = deferred<never>();
let view: Rendered | undefined;
let launcher: LauncherApi;

function Probe() {
  launcher = useLauncher();
  return null;
}

/** 此刻唯一的那条会话；没有为 null。单局的用例里多出一条就是写错了。 */
function soleSession(): SessionState | null {
  const all = launcher.state.sessions;
  if (all.length > 1) throw new Error(`应至多一条会话，实为 ${all.length} 条`);
  return all.length === 0 ? null : all[0];
}

/** 此刻唯一那一局的会话 id：游戏日志与退出事件按它投递。 */
function soleId(): string {
  const s = soleSession();
  if (s === null) throw new Error("此刻没有会话");
  return s.taskId;
}

const flush = () =>
  act(async () => {
    await settle();
  });

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubCanvas();
  stubMatchMedia(false);
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("launch_game", () => pendingLaunch.promise);
  ipc.overrides.set("cancel_task", () => true);
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("状态岛", () => {
  it("没有会话时不出现；启动后出现，点开列出阶段并能取消启动", async () => {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    expect(document.querySelector("[aria-haspopup='dialog']")).toBeNull();

    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();

    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    // jsdom 窗口宽 1024，按 compact 档只留百分比；阶段 4 起点 0.3，按文件数 2/10 推进到 0.39
    expect(island.getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", "39%"));

    act(() => island.click());
    await flush();
    const stages = [...document.querySelectorAll("[data-state]")].map((el) => [el.textContent, el.getAttribute("data-state")]);
    expect(stages.slice(0, 5)).toEqual([
      ["验证账户", "done"],
      ["检查 Java", "done"],
      ["校验游戏文件", "done"],
      ["补全库文件", "done"],
      ["下载缺失文件2/10 · 1.0 KB/s", "now"],
    ]);
    // 九个阶段去掉「游戏运行中」
    expect(stages).toHaveLength(8);

    const cancel = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === LAUNCH_COPY.cancel);
    if (cancel === undefined) throw new Error("详情里没有取消启动");
    act(() => cancel.click());
    await flush();
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId: session.taskId }]);
  });

  /** 打开着的详情（退场中的不算）。 */
  const liveDetail = () => {
    const panels = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => !el.hasAttribute("data-exiting"));
    if (panels.length !== 1) throw new Error(`应有且只有一个打开着的详情，实为 ${panels.length} 个`);
    return panels[0];
  };
  const stageStates = (scope: ParentNode) => [...scope.querySelectorAll("[data-state]")].map((el) => el.getAttribute("data-state"));

  it("详情在加载期打开：进入运行后阶段清单留到关闭、停在全部完成；关掉再打开不再画清单", async () => {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    expect(stageStates(liveDetail())).toEqual(["done", "done", "done", "done", "now", "todo", "todo", "todo"]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "running", stage_index: 8 }));
    await flush();
    expect(soleSession()?.phase).toBe("running");
    expect(stageStates(liveDetail())).toEqual(Array.from({ length: 8 }, () => "done"));

    act(() => island.click());
    await flush();
    act(() => island.click());
    await flush();
    expect(stageStates(liveDetail())).toEqual([]);
  });

  it("详情在加载期打开、取消启动后：清单留着，停下的那一步是 halted，没有一步还像在进行", async () => {
    const launch = deferred<never>();
    ipc.overrides.set("launch_game", () => launch.promise);
    ipc.overrides.set("cancel_task", () => {
      launch.reject(cancelledError());
      return true;
    });
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    expect(stageStates(liveDetail())).toEqual(["done", "done", "done", "done", "now", "todo", "todo", "todo"]);

    const cancel = [...liveDetail().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === LAUNCH_COPY.cancel);
    if (cancel === undefined) throw new Error("详情里没有取消启动");
    act(() => cancel.click());
    await flush();
    expect(soleSession()).toMatchObject({ phase: "stopped", stopReason: "cancelled" });
    expect(stageStates(liveDetail())).toEqual(["done", "done", "done", "done", "halted", "todo", "todo", "todo"]);
    // 停下的下载那一行只留文件数：速度会让它像还在下载
    expect(liveDetail().querySelectorAll("[data-state]")[4].textContent).toBe("下载缺失文件2/10");
  });

  it("详情头与下载那一行写同一个显示速度：平滑过、离上次换字满 500 ms 才换，不跟着每次上报跳", async () => {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    const download = (finished: number, speed: number) => ({ finished, total: 10, bytes: 0, total_bytes: null, speed });
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: download(2, 1024) }));
    await flush();
    const t0 = Date.now();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    /** 详情头的副行与阶段清单下载那一行末尾写的速度。 */
    const speeds = () => {
      const head = liveDetail().querySelector(`.${styles.headPhase}`)?.textContent;
      const row = liveDetail().querySelectorAll("[data-state]")[4]?.textContent;
      if (head === undefined || head === null || row === undefined || row === null) throw new Error("详情里没有副行或下载那一行");
      return [head.split(" · ").at(-1), row.split(" · ").at(-1)];
    };
    const advance = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });
    // 从 0 开始传：真实速度一开始就是它，直接写
    expect(speeds()).toEqual([formatSpeed(1024), formatSpeed(1024)]);

    await advance(100);
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: download(3, 8192) }));
    await flush();
    // 离上次换字不到 500 ms：照旧
    expect(speeds()).toEqual([formatSpeed(1024), formatSpeed(1024)]);
    await advance(399);
    expect(speeds()).toEqual([formatSpeed(1024), formatSpeed(1024)]);

    // 满 500 ms 换上平均值：既不是旧速度，也不是刚报上来的瞬时速度
    await advance(1);
    const average = formatSpeed(publishSpeed(feedSpeed(startSpeed(1024, t0), 8192, t0 + 100), t0 + 500).shown);
    expect([average === formatSpeed(1024), average === formatSpeed(8192)]).toEqual([false, false]);
    expect(speeds()).toEqual([average, average]);
  });

  it("打开详情时已完成阶段的勾号直接画好，之后新完成的那一步才从小、透明弹出", async () => {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "preparing", stage_index: 3 }));
    await flush();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    const checks = () => [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.stageCheck}`)].map((el) => [el.style.opacity, el.style.transform]);
    expect(checks()).toEqual([
      ["1", "none"],
      ["1", "none"],
      ["1", "none"],
    ]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 0, total: 10, bytes: 0, total_bytes: null, speed: 0 } }));
    await flush();
    expect(checks()).toEqual([
      ["1", "none"],
      ["1", "none"],
      ["1", "none"],
      ["0", "scale(0.6)"],
    ]);
  });

  it("动作行的每个按钮各包一层，随阶段增删时单独淡入淡出；动作行与详情正文都挂着让位，且都走 morph", async () => {
    reflowed.clear();
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    const actions = liveDetail().querySelector(`.${styles.actions}`);
    if (actions === null) throw new Error("详情里没有动作行");
    const items = [...actions.children];
    expect(items.map((el) => el.className)).toEqual([styles.action, styles.action]);
    expect(items.map((el) => el.querySelector("button")?.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.cancel]);
    // 有新按钮插入的换组（加载转运行、失败、崩溃）靠动作行的让位；阶段清单插入时日志区靠详情正文的让位，动作行跟着浮层下沿走
    expect(reflowed.has(actions)).toBe(true);
    // 动作行在浮层底部那一层，那一层与外框都沿 morph 形变：折行或换组时按钮的位移走同一条弹簧，与外框下沿同拍到位
    expect(reflowed.get(actions)).toBe("morph");
    const detail = liveDetail().querySelector(`.${styles.detail}`);
    if (detail === null) throw new Error("详情里没有正文");
    // 清单出没时外框沿 morph 形变：正文的让位走同一条弹簧，被挤开的日志区与外框下沿一起到位
    expect(reflowed.get(detail)).toBe("morph");
  });

  it("详情浮层随内容形变：正文在主体（滚动区）里，动作行在底部那一层、不随主体滚动", async () => {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    const panel = liveDetail();
    // 传了布局键：面板换成主体加底部的结构，宽度由面板上的类名给
    expect(panel.hasAttribute("data-structured")).toBe(true);
    expect(panel.classList.contains(styles.detailPanel)).toBe(true);
    const detail = panel.querySelector(`.${styles.detail}`);
    const actions = panel.querySelector(`.${styles.actions}`);
    if (detail === null || actions === null) throw new Error("详情里没有正文或动作行");
    expect(detail.closest(`.${popoverStyles.body}`)?.parentElement).toBe(panel);
    expect(actions.parentElement?.className).toBe(popoverStyles.footer);
    expect(actions.parentElement?.parentElement).toBe(panel);
    expect(detail.contains(actions)).toBe(false);

    // 交给浮层的布局键：加载中开着、清单在画；进入运行时动作行换一套，键跟着换
    const loading = soleSession();
    if (loading === null) throw new Error("启动后应有会话");
    expect(popoverKeys.at(-1)).toBe(detailLayoutKey(loading, true));
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: loading.taskId, phase: "running", stage_index: 8 }));
    await flush();
    const running = soleSession();
    if (running === null) throw new Error("进入运行后应有会话");
    expect(popoverKeys.at(-1)).toBe(detailLayoutKey(running, true));
    expect(detailLayoutKey(running, true)).not.toBe(detailLayoutKey(loading, true));
  });

  it("运行转崩溃：「结束游戏」那一层退场时不可交互，新插入的「关闭」「查看诊断」各自从小、透明淡入，「完整日志」原地不动", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()?.phase).toBe("running");
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    const actions = liveDetail().querySelector<HTMLElement>(`.${styles.actions}`);
    if (actions === null) throw new Error("详情里没有动作行");
    const [logs, stop] = [...actions.children] as HTMLElement[];
    expect([logs, stop].map((el) => el.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.stopGame]);

    act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(soleSession()?.phase).toBe("crashed");
    const items = [...actions.children] as HTMLElement[];
    expect(items.map((el) => el.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.stopGame, LAUNCH_COPY.dismiss, LAUNCH_COPY.viewCrash]);
    // 挂载时就在的「完整日志」还是原来那一层，不重播入场
    expect(items[0]).toBe(logs);
    expect(logs.hasAttribute("inert")).toBe(false);
    // 退场的「结束游戏」点不到、聚焦不到：叠在顶上来的兄弟上面淡出时，点击落到它下面的按钮
    expect(items[1]).toBe(stop);
    expect(stop.hasAttribute("inert")).toBe(true);
    // 新插入的两个按钮各包一层，起点是 insertItem 的 initial
    expect(items.slice(2).map((el) => [el.className, el.hasAttribute("inert"), el.style.opacity, el.style.transform])).toEqual([
      [styles.action, false, "0", "scale(0.98)"],
      [styles.action, false, "0", "scale(0.98)"],
    ]);
  });

  describe("新插入的按钮不与压着它的按钮叠着画：先停在全透明，等滑过来的兄弟让开、原地退场的按钮淡完再淡入", () => {
    // jsdom 不做布局、也没有 Web Animations：动作行各项的布局矩形与「完整日志」身上让位的那一段轨迹由这里给出，
    // 按钮上的 animate 只记下调用。动作行右对齐，「完整日志」在最左，崩溃后右边插进「收起」「查看诊断」，它从右边滑回来
    const GAP = 8;
    const LOGS_W = 76;
    const DISMISS_W = 56;
    interface Box {
      left: number;
      width: number;
      /** 不写的在第一行。 */
      top?: number;
    }
    interface Hold {
      button: HTMLButtonElement;
      frames: Keyframe[];
      options: KeyframeAnimationOptions;
      fill: FillMode | undefined;
      startTime: number | null;
      cancelled: boolean;
    }
    let boxes: Map<string, Box>;
    let passage: { startTime: number; effect: FakeKeyframeEffect } | null;
    let holds: Hold[];
    // 换组之后排到下一帧的回调由这里收着，用例在 firstFrame 里按 frameAt 跑；framer-motion 在模块加载时已取走 jsdom 自己的那个，不受影响
    let pendingFrames: FrameRequestCallback[];
    /** 换组之后第一帧跑 rAF 回调的那一刻：比提交时的 performance.now() 晚，起步时刻必须按它算。 */
    let frameAt: number;

    class FakeKeyframeEffect {
      constructor(
        private readonly frames: Keyframe[],
        private readonly ms: number,
      ) {}
      getKeyframes() {
        return this.frames.map((frame, i) => ({ ...frame, offset: null, computedOffset: i / (this.frames.length - 1), easing: "linear", composite: "auto" }));
      }
      getTiming() {
        const duration = this.ms;
        return { duration };
      }
    }

    const boxOf = (el: HTMLElement): Box | null => {
      if (!el.classList.contains(styles.action)) return null;
      const box = boxes.get(String(el.textContent));
      if (box === undefined) throw new Error(`动作行里的「${el.textContent}」没有登记布局`);
      return box;
    };

    beforeEach(() => {
      boxes = new Map();
      passage = null;
      holds = [];
      pendingFrames = [];
      frameAt = performance.now() + 20 + Math.round(Math.random() * 600) / 10;
      vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => pendingFrames.push(callback));
      vi.stubGlobal("KeyframeEffect", FakeKeyframeEffect);
      // jsdom 自己的 offset* 恒为 0：动作行以外的元素照旧给 0
      vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (this: HTMLElement) {
        const box = boxOf(this);
        return box === null ? 0 : box.left;
      });
      vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
        const box = boxOf(this);
        return box === null ? 0 : box.width;
      });
      vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
        const box = boxOf(this);
        return box === null || box.top === undefined ? 0 : box.top;
      });
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
        return boxOf(this) === null ? 0 : 30;
      });
      Object.defineProperty(HTMLElement.prototype, "getAnimations", {
        configurable: true,
        writable: true,
        value: function (this: HTMLElement) {
          const sliding = this.classList.contains(styles.action) && this.textContent === ISLAND_COPY.fullLog && !this.hasAttribute("inert");
          return passage !== null && sliding ? [passage] : [];
        },
      });
      // 只装在按钮上：framer-motion 看 Element.prototype 上有没有 animate 决定走不走 Web Animations，让位看容器（div）有没有
      Object.defineProperty(HTMLButtonElement.prototype, "animate", {
        configurable: true,
        writable: true,
        value: function (this: HTMLButtonElement, frames: Keyframe[], options: KeyframeAnimationOptions) {
          const hold: Hold = { button: this, frames, options, fill: undefined, startTime: null, cancelled: false };
          holds.push(hold);
          return {
            get startTime() {
              return hold.startTime;
            },
            set startTime(value: number | null) {
              hold.startTime = value;
            },
            effect: {
              updateTiming(timing: OptionalEffectTiming) {
                hold.fill = timing.fill;
              },
            },
            cancel() {
              hold.cancelled = true;
            },
          };
        },
      });
    });
    afterEach(() => {
      Reflect.deleteProperty(HTMLElement.prototype, "getAnimations");
      Reflect.deleteProperty(HTMLButtonElement.prototype, "animate");
    });

    /**
     * 跑一遍这时排着的帧回调：换组之后的第一帧，跑的时候此刻是 frameAt。主线程前面压着长任务时，帧的时间戳是这一帧开始排的时刻、
     * 比提交还早，这里也给一个比提交早的时间戳，起步时刻不能取它。
     */
    async function firstFrame() {
      const due = pendingFrames.splice(0);
      const stamp = performance.now() - 64;
      const clock = vi.spyOn(performance, "now").mockReturnValue(frameAt);
      try {
        act(() => {
          for (const callback of due) callback(stamp);
        });
      } finally {
        clock.mockRestore();
      }
      await flush();
    }

    /** 运行中打开详情，再让游戏崩溃，画出崩溃后的第一帧：动作行从「完整日志」「结束游戏」换成「完整日志」「收起」「查看诊断」。 */
    async function crashWithDetailOpen() {
      ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
      view = render(
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <StatusIsland />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>,
      );
      await flush();
      await act(async () => {
        await launcher.actions.launch("生存");
        await settle();
      });
      const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
      if (island === null) throw new Error("状态岛没有出现");
      act(() => island.click());
      await flush();
      expect(holds).toEqual([]);
      pendingFrames.length = 0;
      act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
      await flush();
      expect(soleSession()?.phase).toBe("crashed");
      // 换组的那次提交本身不挂淡出与停住，等到第一帧
      expect(holds).toEqual([]);
      await firstFrame();
    }

    const buttonOf = (label: string) => {
      const found = [...liveDetail().querySelectorAll<HTMLButtonElement>(`.${styles.action}:not([inert]) button`)].filter((b) => b.textContent === label);
      if (found.length !== 1) throw new Error(`动作行里应有且只有一个「${label}」，实为 ${found.length} 个`);
      return found[0];
    };

    // 起点 dx 在 72 以下时只压过「收起」（「完整日志」右沿到「查看诊断」左沿是 8 + 56 + 8），以上时两颗都压过
    it.each([
      ["只压过「收起」", 40 + Math.round(Math.random() * 25)],
      ["两颗都压过", 100 + Math.round(Math.random() * 40)],
    ])("%s：各自等到「完整日志」最后一次压在自己上面之后的那一帧才开始淡入", async (_, dx) => {
      const crashW = 60 + Math.round(Math.random() * 40);
      const dismissLeft = LOGS_W + GAP;
      const crashLeft = dismissLeft + DISMISS_W + GAP;
      boxes.set(ISLAND_COPY.fullLog, { left: 0, width: LOGS_W });
      // 退场的「结束游戏」：popLayout 抽出布局之前要量它。摆在不压着新按钮的地方，这两条只看让位；压着时见下面的用例
      boxes.set(LAUNCH_COPY.stopGame, { left: 400, width: 88 });
      boxes.set(LAUNCH_COPY.dismiss, { left: dismissLeft, width: DISMISS_W });
      boxes.set(LAUNCH_COPY.viewCrash, { left: crashLeft, width: crashW });
      const track = springTrack("morph", dx, 0, 0, 0);
      const start = performance.now() + 1000 + Math.round(Math.random() * 1e5) / 10;
      passage = { startTime: start, effect: new FakeKeyframeEffect(track.frames, track.duration) };
      const xs = track.frames.map((frame) => parseFloat(String(frame.translate)));
      const step = track.duration / (xs.length - 1);
      /** 「完整日志」压在 [left, left + width) 上的最后一个关键帧之后那一帧的时刻；从没压上时为 null。 */
      const clearOf = (box: Box) => {
        let last = -1;
        xs.forEach((x, i) => {
          if (x + LOGS_W > box.left && x < box.left + box.width) last = i;
        });
        return last < 0 ? null : start + (last + 1) * step;
      };

      await crashWithDetailOpen();

      const dismissAt = clearOf({ left: dismissLeft, width: DISMISS_W });
      const crashAt = clearOf({ left: crashLeft, width: crashW });
      // 前提：「收起」紧挨着「完整日志」的终点，一定被压过；「查看诊断」按 dx 分两种
      if (dismissAt === null) throw new Error("「收起」应当被「完整日志」压过");
      expect(crashAt !== null).toBe(dx > GAP + DISMISS_W + GAP);
      const expected = [{ label: LAUNCH_COPY.dismiss, startTime: dismissAt }, ...(crashAt === null ? [] : [{ label: LAUNCH_COPY.viewCrash, startTime: crashAt }])];
      expect(holds.map((h) => h.button.textContent)).toEqual(expected.map((e) => e.label));
      // 起步时刻不做精确相等：这里按「帧数 × 每帧毫秒」算，实现按「关键帧偏移 × 总时长」算，两种算法的浮点结果偶尔差一个末位（约 1e-12 毫秒）。
      // 比到小数点后 6 位：相邻两个关键帧隔 8 毫秒多，错开一帧照样挂
      expected.forEach((e, i) => expect(holds[i].startTime, e.label).toBeCloseTo(e.startTime, 6));
      expect(holds.map((h) => h.button)).toEqual(expected.map((e) => buttonOf(e.label)));
      for (const hold of holds) {
        // 从全透明淡到按钮自己的透明度，淡入用 fade.in；起步之前停在第一帧
        expect(hold.frames).toEqual([{ opacity: 0 }, {}]);
        expect(hold.options.duration).toBe(fade.in.duration * 1000);
        expect(hold.fill).toBe("backwards");
      }
      // 停住的时长确实覆盖了压着的那一段：起步时「完整日志」已离开「收起」
      const leftAt = Math.round((dismissAt - start) / step);
      expect(xs[leftAt] + LOGS_W).toBeLessThanOrEqual(dismissLeft);
      expect(xs[leftAt - 1] + LOGS_W).toBeGreaterThan(dismissLeft);
    });

    it("让位没有起动画（减少动画，或这次没有兄弟被挪动），退场的按钮也不压着新按钮：新按钮照常淡入，不停住", async () => {
      boxes.set(ISLAND_COPY.fullLog, { left: 0, width: LOGS_W });
      boxes.set(LAUNCH_COPY.stopGame, { left: 400, width: 88 });
      boxes.set(LAUNCH_COPY.dismiss, { left: LOGS_W + GAP, width: DISMISS_W });
      boxes.set(LAUNCH_COPY.viewCrash, { left: LOGS_W + GAP + DISMISS_W + GAP, width: 80 });
      await crashWithDetailOpen();
      expect(holds).toEqual([]);
    });

    const isFadeOut = (hold: Hold) => hold.frames.length === 2 && hold.frames[0].opacity === undefined && hold.frames[1].opacity === 0;
    const QUICK_MS = fade.quick.duration * 1000;

    /** 退场项按钮上的那一段淡出：钉在 at 起步、用 fade.quick 淡到全透明并停在那里。 */
    function expectFadedAway(hold: Hold, at: number) {
      expect(hold.frames).toEqual([{}, { opacity: 0 }]);
      expect(hold.options.duration).toBe(QUICK_MS);
      expect(hold.fill).toBe("forwards");
      expect(hold.startTime).toBe(at);
    }

    // 「收起」与「查看诊断」都落在退场的「结束游戏」原处；「完整日志」从右边滑回来只压过「收起」
    it.each([
      ["让位早已走完", -2000],
      ["让位晚于退场的按钮淡完", 1000],
    ])("退场的按钮与滑过来的兄弟都压着新按钮（%s）：新按钮等两者里晚的那个", async (_, offset) => {
      const dx = 40 + Math.round(Math.random() * 25);
      const crashW = 60 + Math.round(Math.random() * 40);
      const dismissLeft = LOGS_W + GAP;
      const crashLeft = dismissLeft + DISMISS_W + GAP;
      boxes.set(ISLAND_COPY.fullLog, { left: 0, width: LOGS_W });
      boxes.set(LAUNCH_COPY.stopGame, { left: dismissLeft, width: 88 + Math.round(Math.random() * 20) });
      boxes.set(LAUNCH_COPY.dismiss, { left: dismissLeft, width: DISMISS_W });
      boxes.set(LAUNCH_COPY.viewCrash, { left: crashLeft, width: crashW });
      const track = springTrack("morph", dx, 0, 0, 0);
      const start = frameAt + offset;
      passage = { startTime: start, effect: new FakeKeyframeEffect(track.frames, track.duration) };
      const xs = track.frames.map((frame) => parseFloat(String(frame.translate)));
      const step = track.duration / (xs.length - 1);
      let last = -1;
      xs.forEach((x, i) => {
        if (x + LOGS_W > dismissLeft) last = i;
      });
      if (last < 0) throw new Error("「收起」应当被「完整日志」压过");
      const passedAt = start + (last + 1) * step;

      await crashWithDetailOpen();

      const [away, ...fadeIns] = holds;
      expectFadedAway(away, frameAt);
      expect(away.button.textContent).toBe(LAUNCH_COPY.stopGame);
      expect(away.button.closest(`.${styles.action}`)?.hasAttribute("inert")).toBe(true);
      expect(fadeIns.some(isFadeOut)).toBe(false);
      const vacated = frameAt + QUICK_MS;
      expect(fadeIns.map((h) => ({ button: h.button, fill: h.fill }))).toEqual([
        { button: buttonOf(LAUNCH_COPY.dismiss), fill: "backwards" },
        { button: buttonOf(LAUNCH_COPY.viewCrash), fill: "backwards" },
      ]);
      // passedAt 与上面的 clearOf 同一种算法，和实现的浮点结果偶尔差一个末位，同样比到小数点后 6 位；vacated 两边是同一个式子，照旧精确比
      expect(fadeIns[0].startTime).toBeCloseTo(Math.max(passedAt, vacated), 6);
      expect(fadeIns[1].startTime).toBe(vacated);
    });

    const JAVA_PARAMS = { mc_version: "1.20.1", current: 8, major: 17, pinned_by: "global" };
    const JAVA_FIX = failureCopy("java_too_old", JAVA_PARAMS, { accountName: "Steve", accountKind: "microsoft", javaPinned: false }).fix.label;

    /**
     * 加载中打开详情，再让启动以 java_too_old 失败：动作行从「完整日志」「取消启动」换成「完整日志」「收起」修复按钮。
     * 面板窄时折行：「完整日志」「收起」留在第一行，「收起」落在退场的「取消启动」原处；修复按钮另起一行。
     * frame 为真时接着画出失败后的第一帧。
     */
    async function failWithDetailOpen(frame = true): Promise<void> {
      const LINE = 278;
      const CANCEL_W = 96;
      const FIX_W = 136;
      boxes.set(LAUNCH_COPY.cancel, { left: LINE - CANCEL_W, width: CANCEL_W });
      boxes.set(ISLAND_COPY.fullLog, { left: LINE - DISMISS_W - GAP - LOGS_W, width: LOGS_W });
      boxes.set(LAUNCH_COPY.dismiss, { left: LINE - DISMISS_W, width: DISMISS_W });
      boxes.set(JAVA_FIX, { left: LINE - FIX_W, width: FIX_W, top: 38 });
      const launch = deferred<never>();
      ipc.overrides.set("launch_game", () => launch.promise);
      view = render(
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <StatusIsland />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>,
      );
      await flush();
      act(() => void launcher.actions.launch("生存"));
      await flush();
      const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
      if (island === null) throw new Error("状态岛没有出现");
      act(() => island.click());
      await flush();
      expect(holds).toEqual([]);
      pendingFrames.length = 0;
      act(() => launch.reject(new IpcError("java_too_old", "Java 太旧", JAVA_PARAMS)));
      await flush();
      expect(soleSession()?.phase).toBe("failed");
      expect(holds).toEqual([]);
      if (frame) await firstFrame();
    }

    it("加载转失败（折行）：退场的「取消启动」压着新插入的「收起」，它先淡到全透明，「收起」等它淡完才淡入；另起一行的修复按钮照常淡入", async () => {
      await failWithDetailOpen();
      expect(holds).toHaveLength(2);
      const [away, dismiss] = holds;
      // 从失败后的第一帧起淡：那一帧画出来时它还是满的，不是一出来就淡掉了一截
      expectFadedAway(away, frameAt);
      expect(away.button.textContent).toBe(LAUNCH_COPY.cancel);
      expect(away.button.closest(`.${styles.action}`)?.hasAttribute("inert")).toBe(true);
      expect(dismiss.button).toBe(buttonOf(LAUNCH_COPY.dismiss));
      expect(dismiss.frames).toEqual([{ opacity: 0 }, {}]);
      expect(dismiss.options.duration).toBe(fade.in.duration * 1000);
      expect(dismiss.fill).toBe("backwards");
      // 「取消启动」淡完的那一刻「收起」才开始淡入：两者没有同时看得见的一帧
      expect(dismiss.startTime).toBe(frameAt + QUICK_MS);
      expect(holds.some((h) => h.button === buttonOf(JAVA_FIX))).toBe(false);
    });

    it("淡出中的退场项又回来了（失败后马上重新启动）：撤掉它按钮上的那段淡出，不停在全透明", async () => {
      await failWithDetailOpen();
      const away = holds[0];
      expect(away.button.textContent).toBe(LAUNCH_COPY.cancel);
      expect(away.cancelled).toBe(false);
      ipc.overrides.set("launch_game", () => deferred<never>().promise);
      act(() => void launcher.actions.launch("生存"));
      await flush();
      expect(soleSession()?.phase).not.toBe("failed");
      // 还是原来那颗按钮：退场没播完，framer-motion 让它原地回来
      expect(buttonOf(LAUNCH_COPY.cancel)).toBe(away.button);
      expect(away.cancelled).toBe(true);
    });

    it("退场项在失败后的第一帧画出来之前就回来了：不给它挂淡出，回来的按钮等原处退场的「收起」淡完再淡入", async () => {
      await failWithDetailOpen(false);
      const cancel = liveDetail().querySelector<HTMLButtonElement>(`.${styles.action}[inert] button`);
      if (cancel === null || cancel.textContent !== LAUNCH_COPY.cancel) throw new Error("退场中的应是「取消启动」");
      ipc.overrides.set("launch_game", () => deferred<never>().promise);
      act(() => void launcher.actions.launch("生存"));
      await flush();
      expect(buttonOf(LAUNCH_COPY.cancel)).toBe(cancel);
      // 两次换组排下的两帧回调一起跑：第一次换组时退场的「取消启动」已经回来，只有第二次换组退场的「收起」淡出
      await firstFrame();
      expect(holds.filter(isFadeOut).map((h) => h.button.textContent)).toEqual([LAUNCH_COPY.dismiss]);
      expect(holds.filter((h) => h.button === cancel).map((h) => ({ frames: h.frames, startTime: h.startTime }))).toEqual([{ frames: [{ opacity: 0 }, {}], startTime: frameAt + QUICK_MS }]);
    });
  });

  describe("结束这一局后动作行不删按钮：结束按钮留在原位改为不可用，「完整日志」不挪", () => {
    function mount() {
      view = render(
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <StatusIsland />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>,
      );
    }

    async function openActions() {
      const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
      if (island === null) throw new Error("状态岛没有出现");
      act(() => island.click());
      await flush();
      const actions = liveDetail().querySelector<HTMLElement>(`.${styles.actions}`);
      if (actions === null) throw new Error("详情里没有动作行");
      return actions;
    }

    /** 动作行此刻的包层与各自的按钮。 */
    const snapshot = (actions: HTMLElement) => {
      const items = [...actions.children];
      const buttons = items.map((el) => {
        const button = el.querySelector("button");
        if (button === null) throw new Error("动作行的包层里没有按钮");
        return button;
      });
      return { items, buttons };
    };

    /** 结束之后：还是原来那几层、原来那几个按钮，结束按钮是「留住的不可用」而不是退场中的旧按钮（退场项保留的是上一帧的属性）。 */
    function expectHeld(actions: HTMLElement, before: ReturnType<typeof snapshot>, label: string) {
      const after = snapshot(actions);
      expect(after.items).toHaveLength(2);
      after.items.forEach((el, i) => expect(el).toBe(before.items[i]));
      after.buttons.forEach((el, i) => expect(el).toBe(before.buttons[i]));
      expect(after.buttons.map((b) => b.textContent)).toEqual([ISLAND_COPY.fullLog, label]);
      const end = after.buttons[1];
      expect(end.hasAttribute("data-disabled")).toBe(true);
      expect(end.getAttribute("aria-disabled")).toBe("true");
      expect(end.getAttribute("aria-busy")).toBeNull();
      expect(after.buttons[0].getAttribute("aria-disabled")).toBeNull();
    }

    const exitGame = () => act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));

    it("运行中游戏退出：「结束游戏」留着、点了不再弹确认", async () => {
      ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
      mount();
      await flush();
      await act(async () => {
        await launcher.actions.launch("生存");
        await settle();
      });
      expect(soleSession()?.phase).toBe("running");
      const actions = await openActions();
      const before = snapshot(actions);
      expect(before.buttons.map((b) => b.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.stopGame]);
      expect(before.buttons[1].hasAttribute("data-disabled")).toBe(false);

      exitGame();
      await flush();
      expect(soleSession()).toMatchObject({ phase: "stopped", stopReason: "exited" });
      expectHeld(actions, before, LAUNCH_COPY.stopGame);

      act(() => before.buttons[1].click());
      await flush();
      expect(document.querySelectorAll('[role="dialog"]:not([data-exiting])')).toHaveLength(1);
      expect(callsOf(ipc, "stop_game")).toEqual([]);
    });

    it("加载中取消启动：「取消启动」留着，转圈停下、改为不可用", async () => {
      const launch = deferred<never>();
      ipc.overrides.set("launch_game", () => launch.promise);
      ipc.overrides.set("cancel_task", () => {
        launch.reject(cancelledError());
        return true;
      });
      mount();
      await flush();
      act(() => void launcher.actions.launch("生存"));
      await flush();
      const actions = await openActions();
      const before = snapshot(actions);
      expect(before.buttons.map((b) => b.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.cancel]);

      act(() => before.buttons[1].click());
      await flush();
      expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
      expect(soleSession()).toMatchObject({ phase: "stopped", stopReason: "cancelled" });
      expectHeld(actions, before, LAUNCH_COPY.cancel);
    });

    it("加载中游戏就退出了：留的是此前显示的「取消启动」，不按结束原因换成「结束游戏」", async () => {
      mount();
      await flush();
      act(() => void launcher.actions.launch("生存"));
      await flush();
      const actions = await openActions();
      const before = snapshot(actions);

      exitGame();
      await flush();
      expect(soleSession()).toMatchObject({ phase: "stopped", stopReason: "exited" });
      expectHeld(actions, before, LAUNCH_COPY.cancel);
    });
  });
});

describe("状态岛按片订阅", () => {
  let commits = 0;

  function mount() {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <Profiler id="island" onRender={() => void (commits += 1)}>
            <StatusIsland />
          </Profiler>
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
  }

  function islandButton(): HTMLButtonElement {
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    return island;
  }

  /**
   * 岛的入场等画出第一帧之后才放行，放行时岛重渲染一次：数提交之前先逐帧推过这一下，数到的才只是用例要数的那些变化。
   * 核对的是入场目标已经换上，不看透明度：同文件前面的用例换计时器时没有排空帧循环，到这里 framer-motion 的帧可能已经不走了
   */
  async function pastEntrance() {
    await stepFrames(3);
    expect(visualElementStore.get(islandButton())?.getProps().animate).toMatchObject({ opacity: 1, scale: 1 });
  }

  async function running() {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    mount();
    await flush();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()).toMatchObject({ instanceId: "生存", phase: "running" });
  }

  function logs() {
    for (let i = 1; i <= 20; i++) {
      act(() => {
        emit(GAME_LOG_EVENT, { session_id: soleId(), version_id: "生存", lines: [{ level: "info", source: "game", text: `第 ${i} 行` }] });
      });
    }
    expect(soleSession()?.logs).toHaveLength(20);
  }

  beforeEach(() => {
    commits = 0;
    renders.InstanceBlock = 0;
    renders.Button = 0;
  });

  it("收起时：20 批游戏日志，状态岛一次都不提交", async () => {
    await running();
    commits = 0;
    logs();
    expect(commits).toBe(0);
  });

  it("展开后：20 批游戏日志只让最近几行跟着换，胶囊、详情头与动作行都不重渲染", async () => {
    await running();
    act(() => islandButton().click());
    await flush();
    // 日志区常驻：还没有日志时也占着位置，首批日志到达时下面的动作行不被推开
    const box = document.querySelector('[role="log"]');
    if (box === null) throw new Error("日志区应在详情打开时就在");
    expect(box.children).toHaveLength(0);
    const before = { ...renders };
    expect(before.InstanceBlock).toBeGreaterThan(0);
    expect(before.Button).toBeGreaterThan(0);
    logs();
    expect(document.querySelector('[role="log"]')).toBe(box);
    const lines = [...document.querySelectorAll('[role="log"] p')].map((p) => p.textContent);
    expect(lines).toHaveLength(4);
    expect(lines.map((l) => l?.slice(l.indexOf(" ") + 1))).toEqual(["第 17 行", "第 18 行", "第 19 行", "第 20 行"]);
    expect(renders).toEqual(before);
  });

  it("会话清空、详情随状态岛退场时，日志区照旧画最后几行，不在淡出途中变空", async () => {
    await running();
    act(() => islandButton().click());
    await flush();
    logs();
    act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 60_000 }));
    await flush();
    expect(soleSession()?.phase).toBe("stopped");
    // 已结束的会话停留 1500 ms 后清空
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });
    expect(soleSession()).toBeNull();
    const exiting = document.querySelector('[data-exiting] [role="log"]');
    if (exiting === null) throw new Error("退场中的详情里应还有日志区");
    const lines = [...exiting.querySelectorAll("p")].map((p) => p.textContent);
    expect(lines.map((l) => l?.slice(l.indexOf(" ") + 1))).toEqual(["第 17 行", "第 18 行", "第 19 行", "第 20 行"]);
  });

  it("计时器只在运行中挂：加载阶段停着不动时不按秒重渲染，进入运行后每秒走一次", async () => {
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    expect(soleSession()?.phase).toBe("preparing");
    await pastEntrance();
    commits = 0;
    // 每秒单独一次 act：一次 act 里的更新会合并成一次提交，数不出每秒一次的重渲染
    for (let i = 0; i < 5; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
    }
    expect(commits).toBe(0);
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "running", stage_index: 8 }));
    await flush();
    expect(soleSession()?.phase).toBe("running");
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", "00:00"));
    commits = 0;
    for (let i = 0; i < 3; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
    }
    expect(commits).toBe(3);
    // jsdom 窗口宽 1024，按 compact 档只留计时
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", "00:03"));
  });

  /** 进到下载阶段，先报一个速度、同一刻再报一个快得多的：显示的字停在前一个，排着一拍补字。 */
  async function downloadingWithPendingSpeed() {
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    await pastEntrance();
    const download = (finished: number, speed: number) =>
      act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished, total: 10, bytes: 0, total_bytes: null, speed } }));
    download(2, 1024);
    await flush();
    return { t0: Date.now(), next: () => download(3, 8192) };
  }

  it("收起时：下载速度到点补字，状态岛一次都不提交（收起的胶囊不写速度）", async () => {
    const { next } = await downloadingWithPendingSpeed();
    next();
    await flush();
    commits = 0;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS);
    });
    expect(commits).toBe(0);
  });

  it("展开后：下载速度到点补字只重画写速度的两行，胶囊、详情头的方块与动作行都不重渲染", async () => {
    const { t0, next } = await downloadingWithPendingSpeed();
    act(() => islandButton().click());
    await flush();
    next();
    await flush();
    const detail = () => {
      const panel = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => !el.hasAttribute("data-exiting"));
      if (panel.length !== 1) throw new Error(`应有且只有一个打开着的详情，实为 ${panel.length} 个`);
      return panel[0];
    };
    /** 详情头的副行与阶段清单下载那一行末尾写的速度。 */
    const speeds = () => {
      const head = detail().querySelector(`.${styles.headPhase}`)?.textContent;
      const row = detail().querySelectorAll("[data-state]")[4]?.textContent;
      if (head === undefined || head === null || row === undefined || row === null) throw new Error("详情里没有副行或下载那一行");
      return [head.split(" · ").at(-1), row.split(" · ").at(-1)];
    };
    expect(speeds()).toEqual([formatSpeed(1024), formatSpeed(1024)]);
    const before = { ...renders };
    expect(before.InstanceBlock).toBeGreaterThan(0);
    expect(before.Button).toBeGreaterThan(0);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS);
    });
    const average = formatSpeed(publishSpeed(feedSpeed(startSpeed(1024, t0), 8192, t0), t0 + SPEED_REFRESH_MS).shown);
    expect([average === formatSpeed(1024), average === formatSpeed(8192)]).toEqual([false, false]);
    expect(speeds()).toEqual([average, average]);
    expect(renders).toEqual(before);
  });

  it("只改数字的重渲染不量布局：下载进度一路走、百分比位数不变，布局动画不读胶囊的尺寸", async () => {
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 0, total: 100, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    const island = islandButton();
    expect(island.getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", "30%"));
    const rects = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect");
    commits = 0;
    for (let i = 1; i <= 20; i++) {
      act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: i, total: 100, bytes: 0, total_bytes: null, speed: 1024 } }));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(20);
      });
    }
    expect(island.getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", "39%"));
    expect(commits).toBeGreaterThanOrEqual(20);
    expect(rects.mock.contexts.filter((el) => el === island)).toHaveLength(0);
    rects.mockRestore();
  });

  it("regular 档运行中：每秒的重渲染不量布局，计时多出一位那一下才量", async () => {
    vi.stubGlobal("innerWidth", 1280);
    await running();
    const since = soleSession()?.runningSince;
    if (since === undefined || since === null) throw new Error("运行会话缺少运行起点");
    const island = islandButton();
    const label = (elapsedMs: number) => ISLAND_COPY.label("生存", SESSION_COPY.running(elapsedMs));
    const tick = () =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
    const rects = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect");
    const measures = () => rects.mock.contexts.filter((el) => el === island).length;

    commits = 0;
    for (let i = 0; i < 5; i++) await tick();
    expect(commits).toBe(5);
    expect(island.getAttribute("aria-label")).toBe(label(5000));
    expect([...island.querySelectorAll("span")].find((el) => el.textContent === "00:05")?.className).toBe(styles.value);
    expect(measures()).toBe(0);

    vi.setSystemTime(since + 3_598_000);
    await tick();
    expect(island.getAttribute("aria-label")).toBe(label(3_599_000));
    expect(measures()).toBe(0);

    await tick();
    expect(island.getAttribute("aria-label")).toBe(label(3_600_000));
    expect(measures()).toBeGreaterThan(0);
    rects.mockRestore();
  });
});

describe("状态岛胶囊的动效", () => {
  function mount() {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
  }

  function islandButton(): HTMLButtonElement {
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    return island;
  }

  async function running() {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await flush();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()?.phase).toBe("running");
  }

  const exitGame = (crashed: boolean) => act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: crashed ? 1 : 0, crashed, killed: false, duration_ms: 60_000 }));

  it("阶段文字一变整行换成新节点（旧行留着退场），只改百分比时同一行原地更新", async () => {
    // regular 档才写阶段文字
    vi.stubGlobal("innerWidth", 1280);
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    const faces = () => [...islandButton().querySelectorAll<HTMLElement>(`.${styles.face}`)];
    const reserves = () => [...islandButton().querySelectorAll<HTMLElement>(`.${styles.reserve}`)];
    const [preparing] = faces();
    expect(preparing.textContent).toBe(`${PHASE_LABEL.preparing}0%`);
    // 占宽的候选与显示的行在同一格：三个加载阶段按 99% 占位，再加「正在结束…」
    const slot = reserves();
    expect(slot.map((el) => el.textContent)).toEqual([`${PHASE_LABEL.preparing}99%`, `${PHASE_LABEL.downloading}99%`, `${PHASE_LABEL.launching}99%`, SESSION_COPY.stopping]);
    expect(slot.every((el) => el.parentElement === preparing.parentElement && el.getAttribute("aria-hidden") === "true")).toBe(true);
    const rects = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect");
    const measures = () => rects.mock.contexts.filter((el) => el === islandButton()).length;

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 0, total: 10, bytes: 0, total_bytes: null, speed: 0 } }));
    await flush();
    const after = faces();
    // 新行的百分数从底边进度条此刻的位置起步：这一刻还没出帧，条还在 0%，新行不先报出 30%（之后逐帧走，见 StatusIsland.progress.test.tsx）
    expect(after.map((el) => el.textContent)).toEqual([`${PHASE_LABEL.preparing}0%`, `${PHASE_LABEL.downloading}0%`]);
    expect(after[0]).toBe(preparing);
    const downloading = after[1];
    // 新行从下方入场，起点是 lineSwap 的 enter
    expect([downloading.style.opacity, downloading.style.transform]).toEqual(["0", "translateY(4px)"]);
    // 换的只是格里的那一行：候选还是那几个节点，胶囊宽度不变，布局动画不量胶囊
    expect(reserves()).toEqual(slot);
    expect(measures()).toBe(0);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 0 } }));
    await flush();
    expect(faces().at(-1)).toBe(downloading);
    // 百分数跟底边进度条同一种平滑，逐帧走过去（StatusIsland.progress.test.tsx 逐帧看）：这一刻还没出帧，字不当场跳到新值，读屏的名称已是新值
    expect(downloading.textContent).toBe(`${PHASE_LABEL.downloading}0%`);
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", `${PHASE_LABEL.downloading} 39%`));

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "launching", stage_index: 6 }));
    await flush();
    expect(faces().at(-1)?.textContent).toMatch(new RegExp(`^${PHASE_LABEL.launching}\\d+%$`));
    expect(reserves()).toEqual(slot);
    expect(measures()).toBe(0);
    rects.mockRestore();
  });

  it("第二段的槽：单格网格，显示的行宽度记 0 再撑满格子，候选不可见只占宽", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\n\.second\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*minmax\(0, 1fr\);/);
    expect(css).toMatch(/\n\.face,\s*\.reserve\s*\{[^}]*grid-area:\s*1 \/ 1;/);
    expect(css).toMatch(/\n\.face\s*\{\s*width:\s*0;\s*min-width:\s*100%;\s*\}/);
    expect(css).toMatch(/\n\.reserve\s*\{\s*visibility:\s*hidden;\s*\}/);
  });

  it("运行转崩溃：绿点留着退场，红点同时弹出", async () => {
    mount();
    await running();
    expect(islandButton().querySelectorAll(`.${styles.runningDot}`)).toHaveLength(1);
    exitGame(true);
    await flush();
    expect(soleSession()?.phase).toBe("crashed");
    expect(islandButton().querySelectorAll(`.${styles.runningDot}`)).toHaveLength(1);
    const danger = islandButton().querySelectorAll<HTMLElement>(`.${styles.dangerDot}`);
    expect(danger).toHaveLength(1);
    // 小标记的 dot 档：从 0 弹出，同时淡入
    expect([danger[0].style.opacity, danger[0].style.transform]).toEqual(["0", "scale(0)"]);
  });

  it("减少动画：状态点与阶段勾号出现时只淡入，不从小处弹出", async () => {
    view = render(
      <MotionConfig reducedMotion="always">
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <StatusIsland />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => islandButton().click());
    await flush();
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "preparing", stage_index: 1 }));
    await flush();
    const [check] = [...document.querySelectorAll<HTMLElement>(`[role="dialog"]:not([data-exiting]) .${styles.stageCheck}`)];
    if (check === undefined) throw new Error("完成的阶段没有画勾");
    expect([check.style.opacity, check.style.transform]).toEqual(["0", ""]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "running", stage_index: 8 }));
    await flush();
    const dot = islandButton().querySelector<HTMLElement>(`.${styles.runningDot}`);
    if (dot === null) throw new Error("运行中应有状态点");
    expect([dot.style.opacity, dot.style.transform]).toEqual(["0", ""]);
  });

  // 抖动层确实在崩溃时晃、胶囊与行自己不平移，要逐帧采样，在 StatusIsland.shake.test.tsx；这里只管它包住了谁。
  // 详情浮层经 portal 挂在浮层根里，DOM 上无论如何都不在抖动层内，断言它在外面什么也测不到，所以不写
  it("抖动层只包胶囊本身：读屏播报在它外面，崩溃时不跟着晃", async () => {
    mount();
    await running();
    const island = islandButton();
    const shaker = island.parentElement;
    if (shaker === null || shaker.className !== styles.shaker) throw new Error("胶囊外面应包着抖动层");
    exitGame(true);
    await flush();
    expect(soleSession()?.phase).toBe("crashed");
    const live = document.querySelector<HTMLElement>("[aria-live='polite']");
    expect(live?.textContent).toBe(ISLAND_COPY.announce("生存", PHASE_LABEL.crashed));
    // 视觉隐藏走全局类，不在模块样式里另写一份
    expect(live?.className).toBe("sk-sr-only");
    expect([...shaker.children]).toEqual([island]);
    expect(shaker.contains(live)).toBe(false);
  });

  it("抖动层可以收窄：中列放不下时照旧由胶囊收窄、名字走省略号", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\n\.shaker\s*\{[^}]*min-width:\s*0;/);
    expect(css).toMatch(/\n\.island\s*\{[^}]*overflow:\s*hidden;/);
  });

  it("按下缩放走独立 scale 与按压弹簧，减少动画改降内容透明度；字色与底色同时长过渡；进度填充不常驻 will-change", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\n\.island:active\s*\{\s*scale:\s*0\.97;\s*\}/);
    expect(css).toMatch(/\n\.island\s*\{[^}]*transition:\s*scale var\(--sk-spring-tap-dur\) var\(--sk-spring-tap\),\s*background-color var\(--sk-dur-hover\) var\(--sk-ease\)/);
    expect(css).toMatch(/:global\(\[data-sk-reduced\]\) \.island:active\s*\{\s*scale:\s*none;\s*\}/);
    expect(css).toMatch(/:global\(\[data-sk-reduced\]\) \.island:active \.row\s*\{\s*opacity:\s*0\.85;\s*\}/);
    expect(css).toMatch(/\n\.second\s*\{[^}]*transition:\s*color var\(--sk-dur-hover\) var\(--sk-ease\);/);
    expect(css).not.toMatch(/will-change/);
  });

  it("运行点的呼吸与侧栏角标同一套关键帧，缩放走独立属性，挂在点里面那层、不随色调撤掉", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const breath = /@keyframes breath\s*\{([\s\S]*?)\n\}/.exec(css);
    if (breath === null) throw new Error("样式里没有 breath 关键帧");
    expect(breath[1]).toMatch(/50%\s*\{\s*scale:\s*0\.82;\s*opacity:\s*0\.55;\s*\}/);
    expect(breath[1]).not.toMatch(/transform/);
    expect(css).toMatch(/\n:global\(:root\[data-sk-breath\]:not\(\[data-sk-reduced\]\)\) \.breathing\s*\{[^}]*animation:\s*breath/);
    // 外层归入场与退场（内联的透明度），呼吸不能挂在它上面，否则 CSS 动画盖过退场的透明度
    expect(css).not.toMatch(/\.runningDot\s*\{[^}]*animation/);
  });

  it("运行点分两层：外层是入场、退场的 motion 元素，呼吸与底色在里面那层", async () => {
    mount();
    await running();
    const dot = islandButton().querySelector<HTMLElement>(`.${styles.runningDot}`);
    if (dot === null) throw new Error("运行中应有状态点");
    expect([...dot.children].map((el) => el.className)).toEqual([styles.breathing]);
    // 入场缩放写在外层的内联样式上，里面那层不带内联的透明度与变换
    expect(dot.style.transform).not.toBe("");
    const inner = dot.children[0] as HTMLElement;
    expect(inner.style.opacity).toBe("");
    expect(inner.style.transform).toBe("");
    // 呼吸相位也对齐在里面那层（不在呼吸窗口内时延迟为 0）
    expect(inner.style.getPropertyValue(BREATH_DELAY_VAR)).toBe("0ms");
    expect(dot.style.getPropertyValue(BREATH_DELAY_VAR)).toBe("");
  });
});

describe("状态岛详情的取消与结束：进行中保持可聚焦", () => {
  /** 打开着的确认框：关闭后在退场动画期间仍挂着，带 data-exiting 的不算。 */
  const openDialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);

  const buttonIn = (scope: ParentNode, text: string) => {
    const el = [...scope.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text);
    if (el === undefined) throw new Error(`找不到按钮 ${text}`);
    return el;
  };

  /** 按浏览器对原生按钮的键盘激活：Enter 的 keydown 没被 preventDefault 就派发 click（jsdom 不做这一步）。 */
  const pressEnter = (el: HTMLElement) =>
    act(() => {
      if (el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }))) el.click();
    });

  async function openIsland() {
    view = render(
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <StatusIsland />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>,
    );
    await flush();
  }

  async function expand() {
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    act(() => island.click());
    await flush();
    const [detail] = openDialogs();
    if (detail === undefined) throw new Error("状态岛详情没有打开");
    return detail;
  }

  it("运行中：确认结束后焦点回到「结束游戏」并留在上面，正在结束期间读出不可用、再按不重复弹确认", async () => {
    onTestFinished(emulateFocusFixup());
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    ipc.overrides.set("stop_game", () => new Promise(() => undefined));
    await openIsland();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()?.phase).toBe("running");
    const detail = await expand();
    const stop = buttonIn(detail, LAUNCH_COPY.stopGame);
    act(() => stop.focus());
    act(() => stop.click());
    await flush();
    const confirm = openDialogs().find((d) => d !== detail);
    if (confirm === undefined) throw new Error("确认框没有打开");
    act(() => buttonIn(confirm, CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();

    expect(callsOf(ipc, "stop_game")).toHaveLength(1);
    expect(openDialogs()).toEqual([detail]);
    expect(stop.isConnected).toBe(true);
    expect(stop.disabled).toBe(false);
    expect(stop.getAttribute("aria-disabled")).toBe("true");
    expect(stop.getAttribute("aria-busy")).toBe("true");
    expect(document.activeElement).toBe(stop);

    pressEnter(stop);
    await flush();
    expect(openDialogs()).toEqual([detail]);
    expect(callsOf(ipc, "stop_game")).toHaveLength(1);
    expect(document.activeElement).toBe(stop);
  });

  it("加载中：按下「取消启动」后焦点留在按钮上，正在结束期间再按不重复取消", async () => {
    onTestFinished(emulateFocusFixup());
    ipc.overrides.set("cancel_task", () => new Promise(() => undefined));
    await openIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const detail = await expand();
    const cancel = buttonIn(detail, LAUNCH_COPY.cancel);
    act(() => cancel.focus());
    pressEnter(cancel);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    expect(cancel.disabled).toBe(false);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(cancel);

    pressEnter(cancel);
    act(() => cancel.click());
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    expect(document.activeElement).toBe(cancel);
  });
});

describe("状态岛上的多局", () => {
  const NOW = T0 + 86_400_000;
  /** 开机接回的两局：「生存」已运行 01:05，「创造」后开、已运行 00:20。 */
  const GAME = runningGameInfo({ started_at: NOW - 70_000, running_since: NOW - 65_000 });
  const OTHER = runningGameInfo({ session_id: "reattach-5151-133000000000000001", version_id: "创造", pid: 5151, started_at: NOW - 30_000, running_since: NOW - 20_000 });

  function mount(reducedMotion: "never" | "always" = "never") {
    view = render(
      <MotionConfig reducedMotion={reducedMotion}>
        <LauncherProvider>
          <ShellProvider>
            <Probe />
            <StatusIsland />
            <OverlayRoot />
          </ShellProvider>
        </LauncherProvider>
      </MotionConfig>,
    );
  }

  function islandButton(): HTMLButtonElement {
    const island = document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
    if (island === null) throw new Error("状态岛没有出现");
    return island;
  }

  /** 这个元素已被 AnimatePresence 标为不在场、留着播退场。这个文件里帧循环可能已经不走，退场项会一直留在 DOM 里。 */
  const leaving = (el: Element) => visualElementStore.get(el)?.presenceContext?.isPresent === false;

  /** 胶囊上在场的「+N」（退场中的不算）；没有为 null。 */
  function countBadge(): HTMLElement | null {
    const present = [...islandButton().querySelectorAll<HTMLElement>(`.${styles.more}`)].filter((el) => !leaving(el));
    if (present.length > 1) throw new Error(`胶囊上应至多一个在场的「+N」，实为 ${present.length} 个`);
    return present.length === 0 ? null : present[0];
  }

  /** 胶囊里画一局的那一面，按 DOM 顺序：换了实例时退场中的旧面在前，新面在后。 */
  const islandFaces = () => [...islandButton().querySelectorAll<HTMLElement>(`.${styles.focus}`)];

  /** 打开着的面板（退场中的不算）：状态岛的详情，确认框开着时也在其中。 */
  const openPanels = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);

  function liveDetail(): HTMLElement {
    const panel = openPanels().find((el) => el.classList.contains(styles.detailPanel));
    if (panel === undefined) throw new Error("状态岛详情没有打开");
    return panel;
  }

  /** 一行里在场的行尾按钮：换按钮时退场的那一个还在原处淡出，带 inert，不算。 */
  function rowEnd(row: Element): HTMLButtonElement | null {
    const [, ...ends] = [...row.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null);
    if (ends.length > 1) throw new Error(`一行里应至多一个在场的行尾按钮，实为 ${ends.length} 个`);
    return ends.length === 0 ? null : ends[0];
  }

  /** 列表里在场的各行（退场中的带 inert，不算）：实例名、阶段文字（换阶段时取新的那一行）、行尾按钮的文字。 */
  const rows = () =>
    [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.session}:not([inert])`)].map((row) => {
      const end = rowEnd(row);
      return [row.querySelector(`.${styles.sessionName}`)?.textContent, [...row.querySelectorAll(`.${styles.sessionFace}`)].at(-1)?.textContent, end === null ? null : end.textContent];
    });

  function rowButton(label: string): HTMLButtonElement {
    const found = liveDetail().querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
    if (found === null) throw new Error(`列表里没有「${label}」`);
    return found;
  }

  function buttonIn(scope: ParentNode, text: string): HTMLButtonElement {
    const found = [...scope.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === text);
    if (found.length !== 1) throw new Error(`应有且只有一个「${text}」，实为 ${found.length} 个`);
    return found[0];
  }

  async function bootTwo(reducedMotion: "never" | "always" = "never") {
    vi.setSystemTime(NOW);
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")], runningGame: { games: [GAME, OTHER], broken_records: [] } });
    ipc.overrides.set("last_launch_log", () => null);
    mount(reducedMotion);
    await flush();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.taskId, s.phase])).toEqual([
      ["生存", GAME.session_id, "running"],
      ["创造", OTHER.session_id, "running"],
    ]);
  }

  async function openIsland() {
    act(() => islandButton().click());
    await flush();
  }

  it("收起时画最后开的那一局，尾部「+1」；可访问名称带上另有几条", async () => {
    await bootTwo();
    expect(countBadge()?.textContent).toBe(ISLAND_COPY.more(1));
    expect(countBadge()?.getAttribute("aria-hidden")).toBe("true");
    // jsdom 窗口宽 1024，按 compact 档只留计时
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("创造", "00:20", 1));
  });

  it("点开先列各局：实例名、已运行时长与行尾的「结束游戏」；点一行进入那一局的详情，「返回列表」回到列表，焦点跟着走", async () => {
    await bootTwo();
    await openIsland();
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.listLabel);
    expect(popoverKeys.at(-1)).toBe(listLayoutKey(launcher.state.sessions, 0));
    expect(rows()).toEqual([
      ["生存", SESSION_COPY.running(65_000), LAUNCH_COPY.stopGame],
      ["创造", SESSION_COPY.running(20_000), LAUNCH_COPY.stopGame],
    ]);
    // 列表里没有单局详情的部件
    expect(liveDetail().querySelector('[role="log"]')).toBeNull();
    expect(liveDetail().querySelector(`.${styles.actions}`)).toBeNull();

    const openSurvival = rowButton(ISLAND_COPY.label("生存", SESSION_COPY.running(65_000)));
    act(() => openSurvival.click());
    await flush();
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("生存"));
    expect(liveDetail().querySelector(`.${styles.headName}`)?.textContent).toBe("生存");
    expect(liveDetail().querySelector(`.${styles.session}`)).toBeNull();
    const actions = liveDetail().querySelector(`.${styles.actions}`);
    if (actions === null) throw new Error("单局详情里没有动作行");
    expect([...actions.querySelectorAll("button")].map((b) => b.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.stopGame]);
    const back = buttonIn(liveDetail(), ISLAND_COPY.backToList);
    expect(document.activeElement).toBe(back);

    act(() => back.click());
    await flush();
    expect(rows().map(([name]) => name)).toEqual(["生存", "创造"]);
    expect(document.activeElement).toBe(rowButton(ISLAND_COPY.label("生存", SESSION_COPY.running(65_000))));
  });

  it("在单局详情里收起正在看的那一局、还剩两局：退回列表，焦点落在列表的第一行，不掉回页面", async () => {
    vi.setSystemTime(NOW);
    const third = runningGameInfo({ session_id: "reattach-6262-133000000000000002", version_id: "冒险", pid: 6262, started_at: NOW - 10_000, running_since: NOW - 5_000 });
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("冒险")], runningGame: { games: [GAME, OTHER, third], broken_records: [] } });
    ipc.overrides.set("last_launch_log", () => null);
    mount();
    await flush();
    act(() => emit(GAME_EXIT_EVENT, { session_id: third.session_id, version_id: "冒险", exit_code: 1, crashed: true, killed: false, duration_ms: 10_000 }));
    await flush();
    await openIsland();
    act(() => rowButton(ISLAND_COPY.label("冒险", PHASE_LABEL.crashed)).click());
    await flush();
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("冒险"));
    const actions = liveDetail().querySelector(`.${styles.actions}`);
    if (actions === null) throw new Error("单局详情里没有动作行");
    const dismiss = buttonIn(actions, LAUNCH_COPY.dismiss);
    act(() => {
      dismiss.focus();
      dismiss.click();
    });
    await flush();
    expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["生存", "创造"]);
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.listLabel);
    expect(rows().map(([name]) => name)).toEqual(["生存", "创造"]);
    expect(document.activeElement).toBe(rowButton(ISLAND_COPY.label("生存", SESSION_COPY.running(65_000))));
  });

  it("逐局结束：确认后只给 stop_game 那一局的会话 id；它退出后行尾的「结束游戏」留在原位改为不可用、另一局照旧，停留到点后回到单局", async () => {
    await bootTwo();
    ipc.overrides.set("stop_game", (args) => {
      const target = [GAME, OTHER].find((g) => g.session_id === args.sessionId);
      if (target === undefined) throw new Error(`没有会话 ${String(args.sessionId)}`);
      emit(GAME_EXIT_EVENT, { session_id: target.session_id, version_id: target.version_id, exit_code: 1, crashed: true, killed: true, duration_ms: 5000 });
      return null;
    });
    await openIsland();
    const stopSurvival = rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.stopGame, "生存"));
    act(() => stopSurvival.click());
    await flush();
    const confirm = openPanels().find((el) => !el.classList.contains(styles.detailPanel));
    if (confirm === undefined) throw new Error("确认框没有打开");
    act(() => buttonIn(confirm, CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();

    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: GAME.session_id }]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "stopped"],
      ["创造", "running"],
    ]);
    expect(rows()).toEqual([
      ["生存", STOPPED_LABEL.killed, LAUNCH_COPY.stopGame],
      ["创造", SESSION_COPY.running(20_000), LAUNCH_COPY.stopGame],
    ]);
    // 留着的是同一个按钮节点，不可用但仍可聚焦；再按不重复弹确认
    expect(rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.stopGame, "生存"))).toBe(stopSurvival);
    expect(stopSurvival.getAttribute("aria-disabled")).toBe("true");
    expect(stopSurvival.disabled).toBe(false);
    act(() => stopSurvival.click());
    await flush();
    expect(openPanels()).toHaveLength(1);
    expect(callsOf(ipc, "stop_game")).toHaveLength(1);

    // 已结束的那一局停留 1500 ms 后拿掉：只剩一局，与只有一局时相同，详情直接是这一局
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });
    expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["创造"]);
    // 「+1」退场：这个文件里帧循环可能已不走，淡完拿掉在 StatusIsland.frames.test.tsx 逐帧看
    expect(countBadge()).toBeNull();
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.label("创造", "00:21"));
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("创造"));
    expect([...liveDetail().querySelectorAll("button")].some((b) => b.textContent === ISLAND_COPY.backToList)).toBe(false);
    expect(liveDetail().querySelector('[role="log"]')).not.toBeNull();
  });

  it("一局停在崩溃卡时启动另一个实例：崩溃那条还在，胶囊画加载中的那一局并带「+1」；收起崩溃那一局后与只有一局时相同", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    mount();
    await flush();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
    await flush();
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    act(() => void launcher.actions.launch("创造"));
    await flush();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "crashed"],
      ["创造", "preparing"],
    ]);
    expect(countBadge()?.textContent).toBe(ISLAND_COPY.more(1));
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("创造", "0%", 1));

    await openIsland();
    expect(rows()).toEqual([
      ["生存", PHASE_LABEL.crashed, LAUNCH_COPY.dismiss],
      ["创造", `${PHASE_LABEL.preparing} 0%`, LAUNCH_COPY.cancel],
    ]);
    act(() => rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")).click());
    await flush();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([["创造", "preparing"]]);
    expect(countBadge()).toBeNull();
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.label("创造", "0%"));
    // 只剩一局：详情直接是这一局，加载中画阶段清单，没有「返回列表」
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("创造"));
    expect(liveDetail().querySelectorAll("[data-state]")).toHaveLength(8);
    expect([...liveDetail().querySelectorAll("button")].some((b) => b.textContent === ISLAND_COPY.backToList)).toBe(false);
    expect(popoverKeys.at(-1)).toBe(detailLayoutKey(launcher.state.sessions[0], true));
  });

  it("列表里取消加载中的那一局：只取消它，崩溃那条不动", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    mount();
    await flush();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    act(() => emit(GAME_EXIT_EVENT, { session_id: soleId(), version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
    await flush();
    const launch = deferred<never>();
    ipc.overrides.set("launch_game", () => launch.promise);
    ipc.overrides.set("cancel_task", () => {
      launch.reject(cancelledError());
      return true;
    });
    act(() => void launcher.actions.launch("创造"));
    await flush();
    const loadingId = launcher.state.sessions[1].taskId;

    await openIsland();
    act(() => rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.cancel, "创造")).click());
    await flush();
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId: loadingId }]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase, s.stopReason])).toEqual([
      ["生存", "crashed", null],
      ["创造", "stopped", "cancelled"],
    ]);
  });

  /** 依次启动这几个实例，每一局进入运行后就崩溃：崩溃卡不算活动会话，后面的实例照常启动。 */
  async function crashOneByOne(ids: readonly string[]) {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    for (const id of ids) {
      await act(async () => {
        await launcher.actions.launch(id);
        await settle();
      });
      const started = launcher.state.sessions.find((s) => s.instanceId === id);
      if (started === undefined || started.phase !== "running") throw new Error(`「${id}」没有进入运行`);
      act(() => emit(GAME_EXIT_EVENT, { session_id: started.taskId, version_id: id, exit_code: 1, crashed: true, killed: false, duration_ms: 60_000 }));
      await flush();
    }
  }

  const crashSurvival = () => act(() => emit(GAME_EXIT_EVENT, { session_id: GAME.session_id, version_id: "生存", exit_code: 1, crashed: true, killed: false, duration_ms: 70_000 }));

  /** 详情里此刻的那一层（列表或单局详情的正文）。 */
  function layer(): HTMLElement {
    const found = liveDetail().querySelector<HTMLElement>(`.${styles.detail}`);
    if (found === null) throw new Error("详情里没有正文");
    return found;
  }

  const shownStyle = (el: HTMLElement) => [el.style.opacity, el.style.transform];

  it("收起时画的那一局换了实例：整面换成新节点，旧面留着退场，新面从下方升入；「+1」是同一个节点、不跟着换", async () => {
    await bootTwo();
    const [before] = islandFaces();
    expect(before.querySelector(`.${styles.name}`)?.textContent).toBe("创造");
    const badge = countBadge();
    // 「生存」在「创造」开局之后崩溃：没看过的崩溃卡排在运行中的前面
    crashSurvival();
    await flush();
    expect(islandButton().getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("生存", PHASE_LABEL.crashed, 1));
    const faces = islandFaces();
    expect(faces).toHaveLength(2);
    expect(faces[0]).toBe(before);
    expect(leaving(before)).toBe(true);
    const after = faces[1];
    expect(after.querySelector(`.${styles.name}`)?.textContent).toBe("生存");
    // lineSwap 的 enter：从下方 4 px、全透明处起步，画出第一帧之后才升入
    expect(shownStyle(after)).toEqual(["0", "translateY(4px)"]);
    expect(after.querySelector(`.${styles.dangerDot}`)).not.toBeNull();
    expect(before.querySelector(`.${styles.runningDot}`)).not.toBeNull();
    expect(countBadge()).toBe(badge);
    expect(badge?.textContent).toBe(ISLAND_COPY.more(1));
  });

  it("同一实例重新启动不换面：还是那一面的节点，只换第二段那一行", async () => {
    mount();
    await flush();
    await crashOneByOne(["生存"]);
    const faces = islandFaces();
    expect(faces).toHaveLength(1);
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    act(() => void launcher.actions.launch("生存"));
    await flush();
    expect(launcher.state.sessions.map((s) => s.phase)).toEqual(["preparing"]);
    expect(islandFaces()).toEqual(faces);
    expect(shownStyle(faces[0])).toEqual(["1", "none"]);
  });

  it.each([
    ["never", ["0", "scale(0.8)"]],
    ["always", ["0", ""]],
  ] as const)("「+1」（减少动画 %s）：岛挂上之后多出一局时按有尺寸的小标记弹入，减少动画时只淡入", async (reducedMotion, entering) => {
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")] });
    mount(reducedMotion);
    await flush();
    await crashOneByOne(["生存"]);
    expect(countBadge()).toBeNull();
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    act(() => void launcher.actions.launch("创造"));
    await flush();
    const badge = countBadge();
    if (badge === null) throw new Error("两局时应带「+1」");
    expect(badge.textContent).toBe(ISLAND_COPY.more(1));
    expect(shownStyle(badge)).toEqual(entering);
  });

  it("「+1」：岛挂上时就有两局的跟着整座岛入场，不单独弹入", async () => {
    await bootTwo();
    const badge = countBadge();
    if (badge === null) throw new Error("两局时应带「+1」");
    expect(shownStyle(badge)).toEqual(["1", "none"]);
  });

  it.each([
    ["never", ["0", "translateX(16px)"], ["0", "translateX(-16px)"]],
    ["always", ["0", ""], ["0", ""]],
  ] as const)(
    "列表与单局详情互换（减少动画 %s）：进到一局从右边滑入、回到列表从左边滑入，动作行与正文同起；浮层打开时的第一层不滑",
    async (reducedMotion, into, backTo) => {
      await bootTwo(reducedMotion);
      await openIsland();
      const list = layer();
      expect(list.style.opacity).toBe("1");
      expect(list.style.transform).not.toMatch(/translate/);

      act(() => rowButton(ISLAND_COPY.label("生存", SESSION_COPY.running(65_000))).click());
      await flush();
      const detail = layer();
      expect(detail).not.toBe(list);
      expect(list.isConnected).toBe(false);
      expect(shownStyle(detail)).toEqual(into);
      const actions = liveDetail().querySelector<HTMLElement>(`.${styles.actions}`);
      if (actions === null) throw new Error("单局详情里没有动作行");
      expect(shownStyle(actions)).toEqual(into);

      act(() => buttonIn(liveDetail(), ISLAND_COPY.backToList).click());
      await flush();
      const again = layer();
      expect(detail.isConnected).toBe(false);
      expect(shownStyle(again)).toEqual(backTo);
      expect(liveDetail().querySelector(`.${styles.actions}`)).toBeNull();

      // 关上再打开：第一层跟着浮层入场，不再滑
      act(() => islandButton().click());
      await flush();
      await openIsland();
      expect(layer().style.transform).not.toMatch(/translate/);
    },
  );

  it("开着列表时来了一局：新行从 0.98、全透明处落到位；收起的那一行留在流里淡出、带 inert，布局键等它淡完才记上一笔", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("空岛")] });
    mount();
    await flush();
    await crashOneByOne(["生存", "创造"]);
    await openIsland();
    const items = () => [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.session}`)];
    const [survival, creative] = items();
    // 列表挂上时就在的行跟着这一层出现，不单独入场
    expect(shownStyle(survival)).toEqual(["1", "none"]);
    expect(popoverKeys.at(-1)).toBe(listLayoutKey(launcher.state.sessions, 0));

    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    act(() => void launcher.actions.launch("空岛"));
    await flush();
    expect(rows().map(([name]) => name)).toEqual(["生存", "创造", "空岛"]);
    const sky = items()[2];
    expect(shownStyle(sky)).toEqual(["0", "scale(0.98)"]);
    expect(popoverKeys.at(-1)).toBe(listLayoutKey(launcher.state.sessions, 0));

    act(() => rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")).click());
    await flush();
    expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["创造", "空岛"]);
    // 还是那三个节点：收起的那一行没抽出流，带 inert 淡出
    expect(items()).toEqual([survival, creative, sky]);
    expect(survival.hasAttribute("inert")).toBe(true);
    expect(leaving(survival)).toBe(true);
    expect(rows().map(([name]) => name)).toEqual(["创造", "空岛"]);
    // 布局键按行换了，但退场还没播完，没记上那一笔：浮层此刻量到的仍是三行高，淡完那一刻才形变（逐帧见 StatusIsland.frames.test.tsx）
    expect(popoverKeys.at(-1)).toBe(listLayoutKey(launcher.state.sessions, 0));
  });

  it("列表里一行换阶段：阶段文字整行换成新节点从下方升入；行尾的「结束游戏」在原处淡出，「收起」淡入", async () => {
    await bootTwo();
    await openIsland();
    const [survival] = [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.session}`)];
    const [runningFace] = [...survival.querySelectorAll<HTMLElement>(`.${styles.sessionFace}`)];
    const stop = rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.stopGame, "生存"));
    crashSurvival();
    await flush();
    const faces = [...survival.querySelectorAll<HTMLElement>(`.${styles.sessionFace}`)];
    expect(faces.map((f) => f.textContent)).toEqual([SESSION_COPY.running(65_000), PHASE_LABEL.crashed]);
    expect(faces[0]).toBe(runningFace);
    expect(shownStyle(faces[1])).toEqual(["0", "translateY(4px)"]);
    // 退场的那一个按钮那一层带 inert，留在原处淡出；新的那一个从略小、全透明处淡入
    expect(stop.closest("[inert]")).not.toBeNull();
    const dismiss = rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存"));
    const wrapper = dismiss.closest<HTMLElement>(`.${styles.rowAction}`);
    if (wrapper === null) throw new Error("行尾按钮外没有那一层");
    expect(shownStyle(wrapper)).toEqual(["0", "scale(0.98)"]);
    expect(rows()[0]).toEqual(["生存", PHASE_LABEL.crashed, LAUNCH_COPY.dismiss]);
  });
});
