// @vitest-environment jsdom
// @module-tag heavy-page
// 收起态的轮廓与动画由渲染器与 IslandOutline 自己的测试负责，这里把 ./island/IslandOutline 换成轻替身，只测点开后的内容：
// - 替身在引擎视图没有主岛也没有面板行时什么都不画；否则画一枚点击区按钮（aria-haspopup="dialog"、aria-expanded、
//   aria-label 即点击区读屏名称，点击调 onOpenChange(!open)），一个 [data-island-lead] 出口放主岛那一面的 renderLead，
//   open 为 true 时把正文画进 role="dialog"、aria-label 为 panelLabel 的容器。没有退场，关上即卸。
// - 用 mountIsland() 挂 Provider 与 StatusIsland，islandButton() 取点击区，openIsland() 点开并返回对话框。
// - 快照在提交后的微任务里送进引擎：每次推事件或改状态后都要 await flush()（settle 会把微任务排空），再读点击区与面板。
// - 不再可用：Popover 的浮层与 popoverStyles、popoverKeys 布局键，islandSlot / islandLayoutKey / detailLayoutKey /
//   listLayoutKey，.detailPanel 与原先收起态按钮的类，[data-exiting] 的退场详情，原先收起态的 framer-motion 元素与它的 Escape 关闭。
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
import { fade } from "../lib/motion";
import { feedSpeed, publishSpeed, SPEED_REFRESH_MS, startSpeed } from "../lib/progress-display";
import { springTrack } from "../lib/slide";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { focusSession } from "../state/selectors";
import { startSession, type SessionState } from "../state/session";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { emulateFocusFixup } from "../test/focus-fixup";
import { bootOverrides, callsOf, cancelledError, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../test/launcher";
import { ISLAND_COPY } from "../copy/shell";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import { ALERT_HOLD_MS } from "./island/engine";
import type { IslandOutlineProps } from "./island/IslandOutline";
import {
  downloadStageNote,
  islandSecond,
  islandListLabel,
  islandSecondText,
  islandTone,
  loadingFinished,
  LOG_LINES,
  stageNote,
  stageState,
  StatusIsland,
} from "./StatusIsland";
import styles from "./StatusIsland.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

// 状态岛里不单独导出的部件按它们必定画出的子部件计数：收起态主岛的出口（renderLead）与详情头各画一个等距方块，详情的动作行全是按钮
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

// 收起态的轮廓替身，写法见文件开头。用 createElement 而不是 JSX：工厂提升到 import 之前执行，不依赖 JSX 运行时的导入次序
vi.mock("./island/IslandOutline", async () => {
  const { createElement: h } = await import("react");
  return {
    IslandOutline: ({ engine, label, panelLabel, open, onOpenChange, renderLead, children }: IslandOutlineProps) => {
      const main = engine.view.main;
      if (main === null && engine.view.panel.length === 0) return null;
      const lead = main === null ? null : renderLead({ id: 0, el: document.createElement("span"), inst: main.inst, icon: main.icon });
      return h(
        "div",
        null,
        h("button", { type: "button", "aria-haspopup": "dialog", "aria-expanded": open, "aria-label": label, onClick: () => onOpenChange(!open) }),
        h("span", { "data-island-lead": "" }, lead),
        open ? h("div", { role: "dialog", "aria-label": panelLabel }, children) : null,
      );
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

describe("列表一行的阶段文字（islandSecond）", () => {
  it("加载阶段：写阶段名与百分比，封顶 99%", () => {
    const s = session({ phase: "downloading", stageIndex: 4, progress: 0.995 });
    expect(islandSecond(s, T0, false)).toEqual({ label: PHASE_LABEL.downloading, value: "99%" });
  });

  it("运行中：写「已运行」加计时，计时进数字槽", () => {
    const s = session({ phase: "running", runningSince: T0, stageIndex: 8, progress: 1 });
    const running = islandSecond(s, T0 + 65_000, false);
    expect(running).toEqual({ label: SESSION_COPY.runningLabel, value: "01:05" });
    // 读屏读到的整句与详情头的「已运行 mm:ss」一字不差
    expect(islandSecondText(running)).toBe(SESSION_COPY.running(65_000));
  });

  it("列表一行的阶段文字用等宽数字：计时的宽度只随位数变", () => {
    const css = readFileSync(resolve(__dirname, "StatusIsland.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(css).toMatch(/\.sessionPhase\s*\{[^}]*font-variant-numeric:\s*tabular-nums/);
  });

  it("正在结束盖过加载与运行的显示", () => {
    expect(islandSecond(session({ phase: "launching", progress: 0.9 }), T0, true)).toEqual({ label: SESSION_COPY.stopping, value: null });
  });

  it("已结束按原因写", () => {
    const cancelled = session({ phase: "stopped", stopReason: "cancelled" });
    expect(islandSecond(cancelled, T0, false).label).toBe(STOPPED_LABEL.cancelled);
    const exited = session({ phase: "stopped", stopReason: "exited", runningSince: T0 });
    expect(islandSecond(exited, T0, false).label).toBe(STOPPED_LABEL.exited);
  });

  it("运行中缺运行起点是状态坏了，直接抛错", () => {
    expect(() => islandSecond(session({ phase: "running" }), T0, false)).toThrow("运行起点");
  });

  it("色调：加载、运行、失败与崩溃、已结束", () => {
    expect(islandTone(session({ phase: "launching" }))).toBe("loading");
    expect(islandTone(session({ phase: "running" }))).toBe("running");
    expect(islandTone(session({ phase: "failed" }))).toBe("danger");
    expect(islandTone(session({ phase: "crashed" }))).toBe("danger");
    expect(islandTone(session({ phase: "stopped" }))).toBe("neutral");
  });
});

describe("列表的读屏名称（islandListLabel）", () => {
  it("只有下载任务时念「下载任务」，有游戏会话时念「游戏会话」", () => {
    expect(islandListLabel(0)).toBe("下载任务");
    expect(islandListLabel(1)).toBe("游戏会话");
    expect(islandListLabel(3)).toBe("游戏会话");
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

// 收起态画哪一局归定级引擎（见 island/engine.test.ts）；focusSession 仍决定加载收尾推满哪一局、命令面板的当前实例，这里只测它自己的取法
describe("当前那一局（focusSession）", () => {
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
    // 崩溃卡在第 2 局开局之前就停着：点启动时已经看到过，取新开的那一局
    const seen = nth(0, { phase: "crashed", phaseSince: T0 + 60_000 });
    expect(focusOf([seen, nth(2)])).toBe("launch-2");
  });

  it("其余取最近开的那一局：运行中、已结束与失败都按开局先后取最后一条", () => {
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

  it("正文不定宽（宽度归面板）；正文右内边距扣掉主体常驻的滚动条槽，下内边距是它与动作行的间距；动作行在底部那一层补齐左右与下沿的留白", () => {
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

/** 挂上 Provider 与状态岛，并等首查与第一份快照送进引擎。 */
async function mountIsland(): Promise<void> {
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

/** 收起态的点击区；此刻没有画出来为 null。 */
function islandButton(): HTMLButtonElement | null {
  return document.querySelector<HTMLButtonElement>("[aria-haspopup='dialog']");
}

/** 点开状态岛，返回画着正文的对话框。 */
async function openIsland(): Promise<HTMLElement> {
  const button = islandButton();
  if (button === null) throw new Error("状态岛没有出现");
  act(() => button.click());
  await flush();
  const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
  if (dialog === null) throw new Error("点开后没有对话框");
  return dialog;
}

/** 启动一局并推到给定阶段，等快照送进引擎后返回这一局的会话 id。 */
async function launchAt(phase: string, stageIndex: number): Promise<string> {
  act(() => void launcher.actions.launch("生存"));
  await flush();
  const id = soleId();
  act(() => emit(LAUNCH_PHASE_EVENT, { task_id: id, phase, stage_index: stageIndex }));
  await flush();
  return id;
}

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
  it("搭建：启动一局后点击区读屏名称里有实例名，点开看到这一局的详情", async () => {
    await mountIsland();
    expect(islandButton()).toBeNull();
    await launchAt("preparing", 1);
    const button = islandButton();
    if (button === null) throw new Error("状态岛没有出现");
    expect(button.getAttribute("aria-label")).toContain("生存");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    const dialog = await openIsland();
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(dialog.getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("生存"));
    // 阶段 1 是「检查 Java」，详情的阶段清单把它标成进行中
    expect(dialog.querySelector("[data-state='now']")?.textContent).toBe("检查 Java");
  });

  it("没有会话时不出现；启动后出现，点开列出阶段并能取消启动", async () => {
    await mountIsland();
    expect(islandButton()).toBeNull();

    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();

    const island = islandButton();
    if (island === null) throw new Error("状态岛没有出现");
    // 读屏名称是主岛那一面的名字与状态；其中的百分数是渲染那一刻平滑值的读数（弹簧刚起步），数值不在这里核对
    expect(island.getAttribute("aria-label")).toMatch(new RegExp(`^${ISLAND_COPY.label("生存", `${PHASE_LABEL.downloading} \\d+%`)}$`));

    const dialog = await openIsland();
    const stages = [...dialog.querySelectorAll("[data-state]")].map((el) => [el.textContent, el.getAttribute("data-state")]);
    expect(stages.slice(0, 5)).toEqual([
      ["验证账户", "done"],
      ["检查 Java", "done"],
      ["校验游戏文件", "done"],
      ["补全库文件", "done"],
      ["下载缺失文件2/10 · 1.0 KB/s", "now"],
    ]);
    // 九个阶段去掉「游戏运行中」
    expect(stages).toHaveLength(8);

    const cancel = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === LAUNCH_COPY.cancel);
    if (cancel === undefined) throw new Error("详情里没有取消启动");
    act(() => cancel.click());
    await flush();
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId: session.taskId }]);
  });

  /** 打开着的详情：关上即卸，此刻挂着的对话框只能有一个。 */
  const liveDetail = () => {
    const panels = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')];
    if (panels.length !== 1) throw new Error(`应有且只有一个打开着的详情，实为 ${panels.length} 个`);
    return panels[0];
  };
  const stageStates = (scope: ParentNode) => [...scope.querySelectorAll("[data-state]")].map((el) => el.getAttribute("data-state"));

  it("详情在加载期打开：进入运行后阶段清单留到关闭、停在全部完成；关掉再打开不再画清单", async () => {
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    await openIsland();
    expect(stageStates(liveDetail())).toEqual(["done", "done", "done", "done", "now", "todo", "todo", "todo"]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "running", stage_index: 8 }));
    await flush();
    expect(soleSession()?.phase).toBe("running");
    expect(stageStates(liveDetail())).toEqual(Array.from({ length: 8 }, () => "done"));

    const island = islandButton();
    if (island === null) throw new Error("进入运行后状态岛不见了");
    act(() => island.click());
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await openIsland();
    expect(stageStates(liveDetail())).toEqual([]);
  });

  it("详情在加载期打开、取消启动后：清单留着，停下的那一步是 halted，没有一步还像在进行", async () => {
    const launch = deferred<never>();
    ipc.overrides.set("launch_game", () => launch.promise);
    ipc.overrides.set("cancel_task", () => {
      launch.reject(cancelledError());
      return true;
    });
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished: 2, total: 10, bytes: 0, total_bytes: null, speed: 1024 } }));
    await flush();
    await openIsland();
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
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    const download = (finished: number, speed: number) => ({ finished, total: 10, bytes: 0, total_bytes: null, speed });
    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: download(2, 1024) }));
    await flush();
    const t0 = Date.now();
    await openIsland();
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
    await mountIsland();
    const id = await launchAt("preparing", 3);
    await openIsland();
    const checks = () => [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.stageCheck}`)].map((el) => [el.style.opacity, el.style.transform]);
    expect(checks()).toEqual([
      ["1", "none"],
      ["1", "none"],
      ["1", "none"],
    ]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: id, phase: "downloading", stage_index: 4, download: { finished: 0, total: 10, bytes: 0, total_bytes: null, speed: 0 } }));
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
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    await openIsland();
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

  it("动作行画在详情正文之外：正文是对话框的直接子层，进入运行换一组按钮后动作行仍不在正文里", async () => {
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const panel = await openIsland();
    /** 详情正文与动作行；两者都得在对话框里。 */
    const parts = () => {
      const detail = panel.querySelector(`.${styles.detail}`);
      const actions = panel.querySelector(`.${styles.actions}`);
      if (detail === null || actions === null) throw new Error("详情里没有正文或动作行");
      return { detail, actions };
    };
    // 正文换内容（清单出没、日志增长）时由它自己的让位接住，动作行不跟着正文一起被挤动或滚走
    const loading = parts();
    expect(loading.detail.parentElement).toBe(panel);
    expect(loading.detail.contains(loading.actions)).toBe(false);
    expect([...loading.actions.querySelectorAll("button")].map((b) => b.textContent)).toEqual([ISLAND_COPY.fullLog, LAUNCH_COPY.cancel]);

    act(() => emit(LAUNCH_PHASE_EVENT, { task_id: soleId(), phase: "running", stage_index: 8 }));
    await flush();
    expect(soleSession()?.phase).toBe("running");
    const running = parts();
    expect(running.detail.parentElement).toBe(panel);
    expect(running.detail.contains(running.actions)).toBe(false);
    expect([...running.actions.querySelectorAll("button")].map((b) => b.textContent)).toContain(LAUNCH_COPY.stopGame);
  });

  it("运行转崩溃：「结束游戏」那一层退场时不可交互，新插入的「关闭」「查看诊断」各自从小、透明淡入，「完整日志」原地不动", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await mountIsland();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()?.phase).toBe("running");
    await flush();
    await openIsland();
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
      await mountIsland();
      await act(async () => {
        await launcher.actions.launch("生存");
        await settle();
      });
      await openIsland();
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
      await mountIsland();
      act(() => void launcher.actions.launch("生存"));
      await flush();
      await openIsland();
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
    async function openActions() {
      const dialog = await openIsland();
      const actions = dialog.querySelector<HTMLElement>(`.${styles.actions}`);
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
      await mountIsland();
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
      await mountIsland();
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
      await mountIsland();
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

  it("展开后：20 批游戏日志只让最近几行跟着换，主岛出口与详情头的方块、动作行都不重渲染", async () => {
    await running();
    await openIsland();
    // 日志区常驻：还没有日志时也占着位置，首批日志到达时下面的动作行不被推开
    const box = document.querySelector('[role="log"]');
    if (box === null) throw new Error("日志区应在详情打开时就在");
    expect(box.children).toHaveLength(0);
    // 点开前主岛出口每次提交画一个方块；点开那次出口与详情头各画一个，动作行的两个按钮各画一次
    const before = { ...renders };
    expect(before).toEqual({ InstanceBlock: 5, Button: 2 });
    logs();
    expect(document.querySelector('[role="log"]')).toBe(box);
    const lines = [...document.querySelectorAll('[role="log"] p')].map((p) => p.textContent);
    expect(lines).toHaveLength(4);
    expect(lines.map((l) => l?.slice(l.indexOf(" ") + 1))).toEqual(["第 17 行", "第 18 行", "第 19 行", "第 20 行"]);
    expect(renders).toEqual(before);
  });

  it("计时器只在运行中挂：加载阶段停着不动时不按秒重渲染，进入运行后每秒走一次", async () => {
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    expect(soleSession()?.phase).toBe("preparing");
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
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", SESSION_COPY.running(0)));
    commits = 0;
    for (let i = 0; i < 3; i++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
    }
    expect(commits).toBe(3);
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.label("生存", SESSION_COPY.running(3000)));
  });

  /** 进到下载阶段，先报一个速度、同一刻再报一个快得多的：显示的字停在前一个，排着一拍补字。 */
  async function downloadingWithPendingSpeed() {
    mount();
    await flush();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const session = soleSession();
    if (session === null) throw new Error("启动后应有会话");
    const download = (finished: number, speed: number) =>
      act(() => emit(LAUNCH_PHASE_EVENT, { task_id: session.taskId, phase: "downloading", stage_index: 4, download: { finished, total: 10, bytes: 0, total_bytes: null, speed } }));
    download(2, 1024);
    await flush();
    return { t0: Date.now(), next: () => download(3, 8192) };
  }

  it("收起时：下载速度到点补字，状态岛一次都不提交（收起态不写速度）", async () => {
    const { next } = await downloadingWithPendingSpeed();
    next();
    await flush();
    commits = 0;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS);
    });
    expect(commits).toBe(0);
  });

  it("展开后：下载速度到点补字只重画写速度的两行，主岛出口与详情头的方块、动作行都不重渲染", async () => {
    const { t0, next } = await downloadingWithPendingSpeed();
    await openIsland();
    next();
    await flush();
    const detail = () => {
      const panel = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')];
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
    // 点开那次与随后报进度那次，主岛出口、详情头与动作行的两个按钮各画一遍；补字之前的计数到此为止
    const before = { ...renders };
    expect(before).toEqual({ InstanceBlock: 7, Button: 4 });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS);
    });
    const average = formatSpeed(publishSpeed(feedSpeed(startSpeed(1024, t0), 8192, t0), t0 + SPEED_REFRESH_MS).shown);
    expect([average === formatSpeed(1024), average === formatSpeed(8192)]).toEqual([false, false]);
    expect(speeds()).toEqual([average, average]);
    expect(renders).toEqual(before);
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

  it("运行中：确认结束后焦点回到「结束游戏」并留在上面，正在结束期间读出不可用、再按不重复弹确认", async () => {
    onTestFinished(emulateFocusFixup());
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    ipc.overrides.set("stop_game", () => new Promise(() => undefined));
    await mountIsland();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(soleSession()?.phase).toBe("running");
    const detail = await openIsland();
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
    await mountIsland();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    const detail = await openIsland();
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

  /** 这个元素已被 AnimatePresence 标为不在场、留着播退场。这个文件里帧循环可能已经不走，退场项会一直留在 DOM 里。 */
  const leaving = (el: Element) => visualElementStore.get(el)?.presenceContext?.isPresent === false;

  /** 打开着的面板（退场中的不算）：状态岛的详情，确认框开着时也在其中。 */
  const openPanels = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].filter((el) => el.closest("[data-exiting]") === null);

  /** 这个面板是状态岛的详情：读屏名称是会话列表，或此刻某一局的单局详情；确认框的名称是它自己的标题。 */
  const isIslandPanel = (el: HTMLElement) => {
    const name = el.getAttribute("aria-label");
    return name === ISLAND_COPY.listLabel || launcher.state.sessions.some((s) => name === ISLAND_COPY.detailsLabel(s.instanceId));
  };

  function liveDetail(): HTMLElement {
    const panel = openPanels().find(isIslandPanel);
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

  it("收起时画最后开的那一局；「+N」由渲染器画，点击区的读屏名称带上其余局数", async () => {
    await bootTwo();
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("创造", SESSION_COPY.running(20_000), 1));
  });

  it("点开先列各局：实例名、已运行时长与行尾的「结束游戏」；点一行进入那一局的详情，「返回列表」回到列表，焦点跟着走", async () => {
    await bootTwo();
    await openIsland();
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.listLabel);
    // 按面板的级别排：最近进入运行的那一局在前
    expect(rows()).toEqual([
      ["创造", SESSION_COPY.running(20_000), LAUNCH_COPY.stopGame],
      ["生存", SESSION_COPY.running(65_000), LAUNCH_COPY.stopGame],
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
    expect(rows().map(([name]) => name)).toEqual(["创造", "生存"]);
    expect(document.activeElement).toBe(rowButton(ISLAND_COPY.label("生存", SESSION_COPY.running(65_000))));
  });

  it("各局的时长各按自己的起点满整秒时跳：起点差半秒的两局不同时换字，进到详情也接着按那一局的整秒走", async () => {
    vi.setSystemTime(NOW);
    const survivalSince = NOW - 65_400;
    const creativeSince = NOW - 20_900;
    const games = [{ ...GAME, running_since: survivalSince }, { ...OTHER, running_since: creativeSince }];
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造")], runningGame: { games, broken_records: [] } });
    ipc.overrides.set("last_launch_log", () => null);
    mount();
    await flush();
    await openIsland();
    // 每 100 毫秒看一次：写着的时长与此刻真实的时长逐次相同，不只是平均每秒走一次
    const sample = async (check: () => void) => {
      for (let i = 0; i < 20; i++) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(100);
        });
        check();
      }
    };
    const runningFor = (since: number) => SESSION_COPY.running(Date.now() - since);
    await sample(() => expect(rows().map(([name, time]) => [name, time])).toEqual([["创造", runningFor(creativeSince)], ["生存", runningFor(survivalSince)]]));

    act(() => rowButton(ISLAND_COPY.label("生存", runningFor(survivalSince))).click());
    await flush();
    await sample(() => expect(liveDetail().querySelector(`.${styles.headPhase}`)?.textContent).toContain(runningFor(survivalSince)));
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
    expect(rows().map(([name]) => name)).toEqual(["创造", "生存"]);
    expect(document.activeElement).toBe(rowButton(ISLAND_COPY.label("创造", SESSION_COPY.running(20_000))));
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
    const confirm = openPanels().find((el) => !isIslandPanel(el));
    if (confirm === undefined) throw new Error("确认框没有打开");
    act(() => buttonIn(confirm, CONFIRM_COPY.stopGame("生存").confirmLabel).click());
    await flush();

    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: GAME.session_id }]);
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "stopped"],
      ["创造", "running"],
    ]);
    // 进行中的各局在前，已结束还停留的那一局排在游戏这一组的末尾
    expect(rows()).toEqual([
      ["创造", SESSION_COPY.running(20_000), LAUNCH_COPY.stopGame],
      ["生存", STOPPED_LABEL.killed, LAUNCH_COPY.stopGame],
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
    // 读屏名称不再带其余局数
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.label("创造", SESSION_COPY.running(21_000)));
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("创造"));
    expect([...liveDetail().querySelectorAll("button")].some((b) => b.textContent === ISLAND_COPY.backToList)).toBe(false);
    expect(liveDetail().querySelector('[role="log"]')).not.toBeNull();
  });

  it("一局停在崩溃卡时启动另一个实例：崩溃的警报保持期内岛上仍是崩溃那一局，过了保持期画加载中的那一局；收起崩溃那一局后与只有一局时相同", async () => {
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
    // 崩溃的警报盖住主岛到保持期满，其间启动的那一局不抢主岛；读屏名称带上面板里另一局
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("生存", PHASE_LABEL.crashed, 1));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ALERT_HOLD_MS);
    });
    // 崩溃那一局降为「刚刚」后仍在面板里有一行，读屏名称照样算进其余会话
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.labelWithOthers("创造", `${PHASE_LABEL.preparing} 0%`, 1));

    await openIsland();
    // 面板先排进行中的，降为「刚刚」的崩溃那一局排在后面
    expect(rows()).toEqual([
      ["创造", `${PHASE_LABEL.preparing} 0%`, LAUNCH_COPY.cancel],
      ["生存", PHASE_LABEL.crashed, LAUNCH_COPY.dismiss],
    ]);
    act(() => rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")).click());
    await flush();
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([["创造", "preparing"]]);
    expect(islandButton()?.getAttribute("aria-label")).toBe(ISLAND_COPY.label("创造", `${PHASE_LABEL.preparing} 0%`));
    // 只剩一局：详情直接是这一局，加载中画阶段清单，没有「返回列表」
    expect(liveDetail().getAttribute("aria-label")).toBe(ISLAND_COPY.detailsLabel("创造"));
    expect(liveDetail().querySelectorAll("[data-state]")).toHaveLength(8);
    expect([...liveDetail().querySelectorAll("button")].some((b) => b.textContent === ISLAND_COPY.backToList)).toBe(false);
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

  /** 列表里画这一实例的那一行：行的先后由引擎定，按实例名找，不按位置取。 */
  function rowOf(name: string): HTMLElement {
    const found = [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.session}`)].filter((row) => row.querySelector(`.${styles.sessionName}`)?.textContent === name);
    if (found.length !== 1) throw new Error(`列表里应有且只有一行「${name}」，实为 ${found.length} 行`);
    return found[0];
  }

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
      const button = islandButton();
      if (button === null) throw new Error("状态岛没有出现");
      act(() => button.click());
      await flush();
      expect(document.querySelector('[role="dialog"]')).toBeNull();
      await openIsland();
      expect(layer().style.transform).not.toMatch(/translate/);
    },
  );

  it("开着列表时来了一局：新行从 0.98、全透明处落到位；收起的那一行留在流里淡出、带 inert", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("空岛")] });
    mount();
    await flush();
    await crashOneByOne(["生存", "创造"]);
    await openIsland();
    const items = () => [...liveDetail().querySelectorAll<HTMLElement>(`.${styles.session}`)];
    // 后崩的「创造」还在警报里排前面，先崩的「生存」已降进「刚刚」
    expect(rows().map(([name]) => name)).toEqual(["创造", "生存"]);
    const survival = rowOf("生存");
    const creative = rowOf("创造");
    // 列表挂上时就在的行跟着这一层出现，不单独入场
    expect(shownStyle(survival)).toEqual(["1", "none"]);
    expect(shownStyle(creative)).toEqual(["1", "none"]);

    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    act(() => void launcher.actions.launch("空岛"));
    await flush();
    expect(rows().map(([name]) => name)).toEqual(["创造", "空岛", "生存"]);
    const sky = rowOf("空岛");
    expect(shownStyle(sky)).toEqual(["0", "scale(0.98)"]);

    act(() => rowButton(ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, "生存")).click());
    await flush();
    expect(launcher.state.sessions.map((s) => s.instanceId)).toEqual(["创造", "空岛"]);
    // 还是那三个节点：收起的那一行没抽出流，带 inert 淡出
    expect(items()).toEqual([creative, sky, survival]);
    expect(survival.hasAttribute("inert")).toBe(true);
    expect(leaving(survival)).toBe(true);
    expect(rows().map(([name]) => name)).toEqual(["创造", "空岛"]);
  });

  it("列表里一行换阶段：阶段文字整行换成新节点从下方升入；行尾的「结束游戏」在原处淡出，「收起」淡入", async () => {
    await bootTwo();
    await openIsland();
    const survival = rowOf("生存");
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
    // 换阶段的还是同一行节点；崩溃的那一局进警报、排到运行中的前面
    expect(rowOf("生存")).toBe(survival);
    expect(rows()).toEqual([
      ["生存", PHASE_LABEL.crashed, LAUNCH_COPY.dismiss],
      ["创造", SESSION_COPY.running(20_000), LAUNCH_COPY.stopGame],
    ]);
  });
});
