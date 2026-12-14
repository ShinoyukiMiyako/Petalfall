// @vitest-environment jsdom
// @module-tag heavy-page
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CONFIRM_COPY } from "../copy/flows";
import type { SessionPhase, Task } from "../domain/types";
import { GAME_EXIT_EVENT, type GameExitEvent } from "../ipc/launch";
import { APP_NAME } from "../lib/app-info";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { sessionOf } from "../state/selectors";
import type { SessionState } from "../state/session";
import type { LauncherState } from "../state/store";
import { render, stubResizeObserver, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle } from "../test/launcher";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";
import { WindowPortProvider, type CloseRequestHandler, type WindowPort } from "./window";
import { afterLaunchMove, afterLaunchPlan, attentionEvents, closeConfirmOptions, useAfterLaunch, useBackgroundAttention, useCloseGuard, type SessionStep } from "./window-behavior";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

interface FakeWindow {
  port: WindowPort & Record<"show" | "minimize" | "restoreWithoutFocus" | "destroy" | "requestAttention", ReturnType<typeof vi.fn>>;
  flags: { focused: boolean; minimized: boolean; maximized: boolean };
  /** 模拟 Alt+F4：依次调用登记的关闭请求处理器，返回是否挡住了默认关闭。 */
  requestClose(): Promise<boolean>;
}

function fakeWindow(init: Partial<FakeWindow["flags"]> = {}): FakeWindow {
  const flags = { focused: true, minimized: false, maximized: false, ...init };
  const handlers = new Set<CloseRequestHandler>();
  const requestClose = async () => {
    let prevented = false;
    for (const handler of [...handlers]) await handler({ preventDefault: () => (prevented = true) });
    return prevented;
  };
  const port = {
    native: true,
    show: vi.fn(async () => {}),
    minimize: vi.fn(async () => {
      flags.minimized = true;
    }),
    restoreWithoutFocus: vi.fn(async () => {
      flags.minimized = false;
    }),
    toggleMaximize: async () => {
      flags.maximized = !flags.maximized;
    },
    close: async () => {
      await requestClose();
    },
    destroy: vi.fn(async () => {}),
    isMaximized: async () => flags.maximized,
    isMinimized: async () => flags.minimized,
    isFocused: async () => flags.focused,
    requestAttention: vi.fn(async () => {}),
    onResized: async () => () => {},
    onFocusChanged: async () => () => {},
    onCloseRequested: async (handler: CloseRequestHandler) => {
      handlers.add(handler);
      return () => {
        handlers.delete(handler);
      };
    },
    onDrop: async () => () => {},
  };
  return { port, flags, requestClose };
}

let view: Rendered | undefined;
let launcher: LauncherApi;
let win: FakeWindow;

function Hooks() {
  useCloseGuard();
  useAfterLaunch();
  useBackgroundAttention();
  launcher = useLauncher();
  return null;
}

async function mount() {
  view = render(
    <WindowPortProvider port={win.port}>
      <LauncherProvider>
        <ShellProvider>
          <Hooks />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </WindowPortProvider>,
  );
  await flush();
}

const flush = () =>
  act(async () => {
    await settle();
  });

const dialogButton = (text: string) => {
  const el = [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')].find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`弹窗里找不到按钮 ${text}`);
  return el;
};

/** 这个实例此刻的会话；没有时抛错。 */
function sessionFor(instanceId: string): SessionState {
  const found = sessionOf(launcher.state, instanceId);
  if (found === null) throw new Error(`「${instanceId}」没有会话`);
  return found;
}

/** 推送这个实例那一局的退出事件，缺省为正常退出。 */
function exitGame(instanceId: string, patch: Partial<GameExitEvent> = {}): void {
  const event: GameExitEvent = { session_id: sessionFor(instanceId).taskId, version_id: instanceId, exit_code: 0, crashed: false, killed: false, duration_ms: 1000, ...patch };
  emit(GAME_EXIT_EVENT, event);
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  bootOverrides(ipc, { instances: [instanceDto("生存")] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  win = fakeWindow();
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  // 假定时器也换了 requestAnimationFrame：先撤用例的替身，还原到的才是假定时器那一份，再由 useRealTimers 收走
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** 只有一局在加载或运行时关闭确认的正文。 */
const ONE_GAME_KEEPS_RUNNING = `游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接本次游戏，否则本次游戏的游玩时长与崩溃诊断将不会记录。`;
/** 两局在加载或运行时关闭确认的正文。 */
const TWO_GAMES_KEEP_RUNNING = `2 个游戏将继续运行。游戏结束前重新打开${APP_NAME}可重新连接这些游戏，否则它们的游玩时长与崩溃诊断将不会记录。`;

describe("关闭确认的文案", () => {
  it("没有会话也没有任务时不确认", () => {
    expect(closeConfirmOptions({ sessions: 0, tasks: 0, downloads: 0, paused: 0, backups: 0 })).toBeNull();
  });

  it("只有一局：正文说游戏会继续运行，取消键是「取消」", () => {
    const options = closeConfirmOptions({ sessions: 1, tasks: 0, downloads: 0, paused: 0, backups: 0 });
    expect(options).toEqual({
      title: CONFIRM_COPY.closeTitle,
      body: ONE_GAME_KEEPS_RUNNING,
      confirmLabel: CONFIRM_COPY.closeConfirm,
      cancelLabel: CONFIRM_COPY.cancel,
      tone: "danger",
    });
  });

  it("两局：正文写局数，取消键是「取消」", () => {
    const options = closeConfirmOptions({ sessions: 2, tasks: 0, downloads: 0, paused: 0, backups: 0 });
    expect(options?.body).toBe(TWO_GAMES_KEEP_RUNNING);
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.cancel);
  });

  it("只有任务：正文写任务数，取消键是「继续下载」", () => {
    const options = closeConfirmOptions({ sessions: 0, tasks: 2, downloads: 2, paused: 0, backups: 0 });
    expect(options?.body).toBe("仍有 2 个下载未完成，关闭后将中断。下次打开时可重试。");
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.keepDownloading);
  });

  it("只有本地任务：不说成下载，取消键是「取消」", () => {
    const options = closeConfirmOptions({ sessions: 0, tasks: 2, downloads: 0, paused: 0, backups: 0 });
    expect(options?.body).toBe("仍有 2 个任务未完成，关闭后将中断。下次打开时可重试。");
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.cancel);
  });

  it("下载与本地任务都有：正文写任务，取消键仍是「继续下载」", () => {
    const options = closeConfirmOptions({ sessions: 0, tasks: 3, downloads: 1, paused: 0, backups: 0 });
    expect(options?.body).toBe("仍有 3 个任务未完成，关闭后将中断。下次打开时可重试。");
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.keepDownloading);
  });

  it("两者都有：合并成一个对话框，正文先会话后任务，取消键是「取消」", () => {
    const options = closeConfirmOptions({ sessions: 2, tasks: 1, downloads: 1, paused: 0, backups: 0 });
    expect(options?.body).toBe(`${TWO_GAMES_KEEP_RUNNING}仍有 1 个下载未完成，关闭后将中断。下次打开时可重试。`);
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.cancel);
  });
});

describe("关闭确认：自动备份", () => {
  it("只有自动备份在跑：正文说备份会中断，取消键是「取消」", () => {
    expect(closeConfirmOptions({ sessions: 0, tasks: 0, downloads: 0, paused: 0, backups: 2 })).toEqual({
      title: CONFIRM_COPY.closeTitle,
      body: "有 2 个实例正在自动备份存档，关闭后此次备份将无法完成。",
      confirmLabel: CONFIRM_COPY.closeConfirm,
      cancelLabel: CONFIRM_COPY.cancel,
      tone: "danger",
    });
  });

  it("与任务同时有：正文按任务、备份的顺序拼接，取消键仍是「继续下载」", () => {
    const options = closeConfirmOptions({ sessions: 0, tasks: 1, downloads: 1, paused: 0, backups: 1 });
    expect(options?.body).toBe(`${CONFIRM_COPY.closeWithTasks(1, 1)}${CONFIRM_COPY.closeWithBackups(1)}`);
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.keepDownloading);
  });
});

describe("关闭确认：暂停着的下载", () => {
  it("接在任务那句后面说暂停不会保留，取消键仍是「继续下载」", () => {
    const options = closeConfirmOptions({ sessions: 0, tasks: 3, downloads: 3, paused: 2, backups: 0 });
    expect(options?.body).toBe("仍有 3 个下载未完成，关闭后将中断。下次打开时可重试。其中 2 个已暂停，暂停状态在关闭后不会保留。");
    expect(options?.cancelLabel).toBe(CONFIRM_COPY.keepDownloading);
  });

  it("没做完的全都暂停着：不说「其中」，只有一个时指它本身", () => {
    expect(closeConfirmOptions({ sessions: 0, tasks: 1, downloads: 1, paused: 1, backups: 0 })?.body).toBe(
      "仍有 1 个下载未完成，关闭后将中断。下次打开时可重试。该下载已暂停，暂停状态在关闭后不会保留。",
    );
    expect(closeConfirmOptions({ sessions: 0, tasks: 2, downloads: 2, paused: 2, backups: 0 })?.body).toBe(
      "仍有 2 个下载未完成，关闭后将中断。下次打开时可重试。这些下载均已暂停，暂停状态在关闭后不会保留。",
    );
  });
});

describe("游戏启动后的窗口动作", () => {
  it("保持打开与最小化照设置执行", () => {
    expect(afterLaunchMove("keep", 3)).toBe("keep");
    expect(afterLaunchMove("minimize", 0)).toBe("minimize");
  });

  it("关闭启动器：暂无进行中的任务时退出，有任务时降级为最小化", () => {
    expect(afterLaunchMove("close", 0)).toBe("exit");
    expect(afterLaunchMove("close", 1)).toBe("minimize");
  });
});

const step = (taskId: string, phase: SessionPhase, reattached = false): SessionStep => ({ taskId, phase, reattached });

describe("游戏启动后：按局记下最小化", () => {
  it("A、B 都因最小化设置最小化过：B 先退不还原，A 再退才还原", () => {
    const s0 = [step("launch-a", "launching")];
    const s1 = [step("launch-a", "running")];
    const a = afterLaunchPlan(s0, s1, new Set(), "minimize", 0);
    expect(a).toEqual({ move: "minimize", minimizedFor: new Set(["launch-a"]), restore: false });

    const s2 = [step("launch-a", "running"), step("launch-b", "launching")];
    const loadingB = afterLaunchPlan(s1, s2, a.minimizedFor, "minimize", 0);
    expect(loadingB).toEqual({ move: null, minimizedFor: new Set(["launch-a"]), restore: false });

    const s3 = [step("launch-a", "running"), step("launch-b", "running")];
    const b = afterLaunchPlan(s2, s3, loadingB.minimizedFor, "minimize", 0);
    expect(b).toEqual({ move: "minimize", minimizedFor: new Set(["launch-a", "launch-b"]), restore: false });

    const s4 = [step("launch-a", "running"), step("launch-b", "stopped")];
    const bExited = afterLaunchPlan(s3, s4, b.minimizedFor, "minimize", 0);
    expect(bExited).toEqual({ move: null, minimizedFor: new Set(["launch-a"]), restore: false });

    const s5 = [step("launch-a", "stopped"), step("launch-b", "stopped")];
    expect(afterLaunchPlan(s4, s5, bExited.minimizedFor, "minimize", 0)).toEqual({ move: null, minimizedFor: new Set(), restore: true });
  });

  it("收起结束态（会话从列表里拿掉）与退出一样划掉它", () => {
    const before = [step("launch-a", "running")];
    expect(afterLaunchPlan(before, [], new Set(["launch-a"]), "minimize", 0)).toEqual({ move: null, minimizedFor: new Set(), restore: true });
  });

  it("接回的局进入运行不最小化、不记在名下；因点启动的那一局最小化过的窗口，在那一局退出时照样还原", () => {
    const reattached = afterLaunchPlan([], [step("reattach-1-2", "running", true)], new Set(), "close", 0);
    expect(reattached).toEqual({ move: null, minimizedFor: new Set(), restore: false });

    const s1 = [step("reattach-1-2", "running", true), step("launch-a", "running")];
    const a = afterLaunchPlan([step("reattach-1-2", "running", true), step("launch-a", "launching")], s1, new Set(), "minimize", 0);
    expect(a).toEqual({ move: "minimize", minimizedFor: new Set(["launch-a"]), restore: false });
    expect(afterLaunchPlan(s1, [step("reattach-1-2", "running", true), step("launch-a", "stopped")], a.minimizedFor, "minimize", 0)).toEqual({
      move: null,
      minimizedFor: new Set(),
      restore: true,
    });
  });

  it("没因它最小化过的局退出：不去动窗口", () => {
    expect(afterLaunchPlan([step("launch-a", "running")], [step("launch-a", "stopped")], new Set(), "minimize", 0)).toEqual({ move: null, minimizedFor: new Set(), restore: false });
  });
});

function task(id: string, status: Task["status"], kind: Task["kind"] = "game"): Task {
  return {
    id,
    kind,
    title: id,
    detail: "",
    instanceId: null,
    status,
    progress: 0,
    bytes: 0,
    totalBytes: null,
    doneBytes: 0,
    transferredBytes: 0,
    batchTransferred: 0,
    batchFiles: 0,
    batchId: null,
    phase: null,
    speedBps: 0,
    startedAt: null,
    pausedMs: 0,
    pausedAt: null,
    attempt: 1,
    error: status === "failed" ? { code: "network_failed", message: "断网" } : null,
    createdAt: 0,
    finishedAt: status === "done" || status === "failed" ? 1 : null,
    spec: { command: "install_version", args: {} },
    gameDir: "D:/Games/.minecraft",
  };
}

function withTasks(tasks: Task[]): LauncherState {
  return { sessions: [], tasks } as unknown as LauncherState;
}

/** 只带判断提醒要看的几个字段的会话。 */
function withSessions(sessions: SessionStep[]): LauncherState {
  return { sessions, tasks: [] } as unknown as LauncherState;
}

describe("后台提醒的事件", () => {
  it("各局各提醒一次：A 停在崩溃卡时 B 启动失败，只为 B 提醒，A 的崩溃不再重复", () => {
    const prev = withSessions([step("launch-a", "crashed"), step("launch-b", "launching")]);
    const next = withSessions([step("launch-a", "crashed"), step("launch-b", "failed")]);
    expect(attentionEvents(prev, next)).toEqual([{ kind: "launch_failed", restore: true }]);
  });

  it("两局同一拍崩溃：各算一条", () => {
    const prev = withSessions([step("reattach-1-1", "running", true), step("reattach-2-2", "running", true)]);
    const next = withSessions([step("reattach-1-1", "crashed", true), step("reattach-2-2", "crashed", true)]);
    expect(attentionEvents(prev, next)).toEqual([
      { kind: "crashed", restore: true },
      { kind: "crashed", restore: true },
    ]);
  });

  it("进行中的任务失败提醒一次，不恢复窗口", () => {
    expect(attentionEvents(withTasks([task("a", "running")]), withTasks([task("a", "failed")]))).toEqual([{ kind: "task_failed", restore: false }]);
  });

  it("新建、导入、修复完成算实例就绪；装 Mod 完成不提醒", () => {
    const prev = withTasks([task("a", "running", "modpack"), task("b", "running", "mod"), task("c", "queued", "repair")]);
    const next = withTasks([task("a", "done", "modpack"), task("b", "done", "mod"), task("c", "done", "repair")]);
    expect(attentionEvents(prev, next)).toEqual([
      { kind: "instance_ready", restore: false },
      { kind: "instance_ready", restore: false },
    ]);
  });

  it("从任务日志恢复出来的失败记录不是这次运行里发生的，不提醒", () => {
    expect(attentionEvents(withTasks([]), withTasks([task("a", "failed")]))).toEqual([]);
  });
});

describe("关闭请求", () => {
  it("没有会话与任务：直接写一次任务记录并销毁窗口", async () => {
    await mount();
    let prevented = false;
    await act(async () => {
      prevented = await win.requestClose();
      await settle();
    });
    expect(prevented).toBe(true);
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(win.port.destroy).toHaveBeenCalledTimes(1);
  });

  it("游戏在启动中：先确认，取消就不关", async () => {
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    await mount();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(CONFIRM_COPY.closeTitle);
    act(() => dialogButton(CONFIRM_COPY.cancel).click());
    await flush();
    expect(win.port.destroy).not.toHaveBeenCalled();
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(0);
  });

  it("游戏退出后自动备份还在跑：先确认，取消就不关；备份完（实例不再报占用）直接关", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存", { activity: "backing_up" })] });
    await mount();
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(CONFIRM_COPY.closeWithBackups(1));
    act(() => dialogButton(CONFIRM_COPY.cancel).click());
    await flush();
    expect(win.port.destroy).not.toHaveBeenCalled();

    ipc.overrides.set("list_instances", () => [instanceDto("生存", { activity: null })]);
    await act(async () => {
      await launcher.actions.reload("instances");
    });
    await act(async () => {
      await win.requestClose();
      await settle();
    });
    expect(win.port.destroy).toHaveBeenCalledTimes(1);
  });

  it("手动备份在任务表里：只算一次任务，不再按自动备份提一遍", async () => {
    ipc.overrides.set("backup_world", () => deferred<never>().promise);
    await mount();
    act(() => void launcher.actions.backupWorld("生存", "w1", "旧世界"));
    await flush();
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    const body = document.querySelector('[role="dialog"]')?.textContent;
    expect(body).toContain("仍有 1 个任务未完成");
    expect(body).not.toContain("自动备份");
  });

  it("两局在跑：确认框写局数；一局退出后停着的结束态不算，改回一局的说法", async () => {
    bootOverrides(ipc, {
      instances: [instanceDto("生存"), instanceDto("创造")],
      runningGame: { games: [runningGameInfo(), runningGameInfo({ session_id: "reattach-4343-133000000000000001", version_id: "创造", pid: 4343 })], broken_records: [] },
    });
    ipc.overrides.set("last_launch_log", () => null);
    await mount();
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(TWO_GAMES_KEEP_RUNNING);
    act(() => dialogButton(CONFIRM_COPY.cancel).click());
    await flush();

    act(() => exitGame("创造"));
    await flush();
    expect(launcher.state.sessions.map((s) => s.phase)).toEqual(["running", "stopped"]);
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    const dialogs = [...document.querySelectorAll('[role="dialog"]')];
    expect(dialogs).toHaveLength(1);
    expect(dialogs[0].textContent).toContain(ONE_GAME_KEEPS_RUNNING);
    expect(dialogs[0].textContent).not.toContain("2 个游戏");
    expect(win.port.destroy).not.toHaveBeenCalled();
  });

  it("确认之后写任务记录再销毁，不结束游戏进程", async () => {
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    await mount();
    act(() => void launcher.actions.launch("生存"));
    await flush();
    await act(async () => {
      void win.requestClose();
      await settle();
    });
    act(() => dialogButton(CONFIRM_COPY.closeConfirm).click());
    await flush();
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(win.port.destroy).toHaveBeenCalledTimes(1);
    expect(callsOf(ipc, "stop_game")).toHaveLength(0);
    expect(callsOf(ipc, "cancel_task")).toHaveLength(0);
  });
});

describe("启动后的窗口行为与后台提醒", () => {
  it("设置为最小化：进入运行时最小化，游戏退出时恢复窗口", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "minimize" }) });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(sessionFor("生存").phase).toBe("running");
    expect(win.port.minimize).toHaveBeenCalledTimes(1);
    act(() => exitGame("生存"));
    await flush();
    expect(win.port.restoreWithoutFocus).toHaveBeenCalledTimes(1);
  });

  it("设置为最小化：两个隔离实例先后点启动、各最小化一次；后开的先退不还原，先开的再退才还原", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })], config: configDto({ after_launch: "minimize" }) });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(win.port.minimize).toHaveBeenCalledTimes(1);
    // 用户把窗口找回来再开第二局
    win.flags.minimized = false;
    await act(async () => {
      await launcher.actions.launch("创造");
      await settle();
    });
    expect(launcher.state.sessions.map((s) => [s.instanceId, s.phase])).toEqual([
      ["生存", "running"],
      ["创造", "running"],
    ]);
    expect(win.port.minimize).toHaveBeenCalledTimes(2);

    act(() => exitGame("创造"));
    await flush();
    expect(win.port.restoreWithoutFocus).not.toHaveBeenCalled();
    act(() => exitGame("生存"));
    await flush();
    expect(win.port.restoreWithoutFocus).toHaveBeenCalledTimes(1);
  });

  it("设置为最小化：别的会话 id 的退出事件不还原窗口", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "minimize" }) });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(win.flags.minimized).toBe(true);
    act(() => emit(GAME_EXIT_EVENT, { session_id: "launch-old", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 1000 } satisfies GameExitEvent));
    await flush();
    expect(sessionFor("生存").phase).toBe("running");
    expect(win.port.restoreWithoutFocus).not.toHaveBeenCalled();
  });

  describe("最小化之后页面 hidden、动画帧停摆", () => {
    const launchThenHide = async () => {
      bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "minimize" }) });
      ipc.overrides.set("launch_game", () => ({ pid: 1 }));
      ipc.overrides.set("last_crash", () => null);
      await mount();
      await act(async () => {
        await launcher.actions.launch("生存");
        await settle();
      });
      expect(win.flags.minimized).toBe(true);
      win.flags.focused = false;
      vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
      vi.stubGlobal("requestAnimationFrame", () => 0);
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
    };

    it("游戏正常退出：窗口恢复，不等任何一帧", async () => {
      await launchThenHide();
      act(() => exitGame("生存"));
      await flush();
      expect(win.flags.minimized).toBe(false);
      expect(sessionFor("生存").phase).toBe("stopped");
    });

    it("游戏崩溃：窗口恢复并请求任务栏提醒，不等任何一帧", async () => {
      await launchThenHide();
      act(() => exitGame("生存", { exit_code: 1, crashed: true }));
      await flush();
      expect(win.flags.minimized).toBe(false);
      expect(win.port.requestAttention).toHaveBeenCalledTimes(1);
      expect(sessionFor("生存").phase).toBe("crashed");
    });
  });

  it("设置为关闭：点启动的一局进入运行时写任务记录并销毁窗口", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "close" }) });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(win.port.destroy).toHaveBeenCalledTimes(1);
  });

  it("设置为关闭：开机接回的一局不再退出；它结束后点启动的下一局照常退出", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "close" }), runningGame: { games: [runningGameInfo()], broken_records: [] } });
    ipc.overrides.set("last_launch_log", () => null);
    await mount();
    expect(sessionFor("生存")).toMatchObject({ phase: "running", runningSince: 1_719_999_009_000, reattached: true });
    expect(win.port.destroy).not.toHaveBeenCalled();
    expect(win.port.minimize).not.toHaveBeenCalled();
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(0);

    act(() => exitGame("生存"));
    await flush();
    act(() => launcher.actions.dismissSession(sessionFor("生存").taskId));
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(win.port.destroy).toHaveBeenCalledTimes(1);
  });

  it("设置为最小化：渲染进程重载后找回的一局不最小化，退出时也不去动窗口", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存")], config: configDto({ after_launch: "minimize" }), runningGame: { games: [runningGameInfo({ reattached: false })], broken_records: [] } });
    ipc.overrides.set("last_launch_log", () => null);
    await mount();
    expect(sessionFor("生存")).toMatchObject({ phase: "running", reattached: true });
    expect(win.port.minimize).not.toHaveBeenCalled();
    act(() => exitGame("生存"));
    await flush();
    expect(sessionFor("生存").phase).toBe("stopped");
    expect(win.port.restoreWithoutFocus).not.toHaveBeenCalled();
    expect(win.port.destroy).not.toHaveBeenCalled();
  });

  it("设置为最小化：开机接回两局都不最小化，逐局退出也不去动窗口", async () => {
    bootOverrides(ipc, {
      instances: [instanceDto("生存"), instanceDto("创造")],
      config: configDto({ after_launch: "minimize" }),
      runningGame: { games: [runningGameInfo(), runningGameInfo({ session_id: "reattach-4343-133000000000000001", version_id: "创造", pid: 4343 })], broken_records: [] },
    });
    ipc.overrides.set("last_launch_log", () => null);
    await mount();
    expect(launcher.state.sessions.map((s) => [s.taskId, s.phase, s.reattached])).toEqual([
      ["reattach-4242-133000000000000000", "running", true],
      ["reattach-4343-133000000000000001", "running", true],
    ]);
    expect(win.port.minimize).not.toHaveBeenCalled();
    act(() => exitGame("创造"));
    await flush();
    act(() => exitGame("生存"));
    await flush();
    expect(launcher.state.sessions.map((s) => s.phase)).toEqual(["stopped", "stopped"]);
    expect(win.port.minimize).not.toHaveBeenCalled();
    expect(win.port.restoreWithoutFocus).not.toHaveBeenCalled();
  });

  it("设置为保持打开：进入运行时不动窗口", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    expect(win.port.minimize).not.toHaveBeenCalled();
    expect(win.port.destroy).not.toHaveBeenCalled();
  });

  it("窗口最小化在后台时崩溃：恢复窗口并请求任务栏提醒", async () => {
    win = fakeWindow({ focused: false, minimized: true });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    ipc.overrides.set("last_crash", () => null);
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    act(() => exitGame("生存", { exit_code: 1, crashed: true }));
    await flush();
    expect(win.port.restoreWithoutFocus).toHaveBeenCalledTimes(1);
    expect(win.port.requestAttention).toHaveBeenCalledTimes(1);
  });

  it("后台时接回的两局先后崩溃：各提醒一次，先崩溃那一局停着的崩溃卡不再重复提醒", async () => {
    win = fakeWindow({ focused: false, minimized: true });
    bootOverrides(ipc, {
      instances: [instanceDto("生存"), instanceDto("创造")],
      runningGame: { games: [runningGameInfo(), runningGameInfo({ session_id: "reattach-4343-133000000000000001", version_id: "创造", pid: 4343 })], broken_records: [] },
    });
    ipc.overrides.set("last_launch_log", () => null);
    ipc.overrides.set("last_crash", () => null);
    await mount();
    expect(launcher.state.sessions).toHaveLength(2);

    act(() => exitGame("生存", { exit_code: 1, crashed: true }));
    await flush();
    expect(win.port.restoreWithoutFocus).toHaveBeenCalledTimes(1);
    expect(win.port.requestAttention).toHaveBeenCalledTimes(1);

    act(() => exitGame("创造", { exit_code: 1, crashed: true }));
    await flush();
    expect(launcher.state.sessions.map((s) => s.phase)).toEqual(["crashed", "crashed"]);
    expect(win.port.requestAttention).toHaveBeenCalledTimes(2);
    // 第一次已把窗口还原出来，第二次只闪任务栏
    expect(win.port.restoreWithoutFocus).toHaveBeenCalledTimes(1);
  });

  it("窗口在前台时崩溃：不打扰任务栏", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    ipc.overrides.set("last_crash", () => null);
    await mount();
    await act(async () => {
      await launcher.actions.launch("生存");
      await settle();
    });
    act(() => exitGame("生存", { exit_code: 1, crashed: true }));
    await flush();
    expect(sessionFor("生存").phase).toBe("crashed");
    expect(win.port.requestAttention).not.toHaveBeenCalled();
  });
});
