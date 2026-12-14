// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { percent } from "../domain/format";
import { GAME_EXIT_EVENT, GAME_LOG_EVENT, LAUNCH_PHASE_EVENT, type GameExitEvent, type GameLogEvent, type LaunchPhaseEvent } from "../ipc/launch";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, cancelledError, deferred, emit, instanceDto, resetRecorder, settle, startedStore, type Deferred } from "../test/launcher";
import { SESSION_LOG_LIMIT } from "../domain/limits";
import type { LogLine } from "../domain/types";
import {
  appendSessionLogs,
  applyPhase,
  backfillSessionLogs,
  reattachedSession,
  sessionExited,
  sessionLaunched,
  sessionPlayedMinutes,
  stageProgress,
  startSession,
  type SessionState,
} from "./session";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const ACCOUNT = { uuid: "u-1", name: "Steve", kind: "microsoft" as const };

function phase(session: SessionState, stageIndex: number, download: SessionState["download"] = null, at = T0): SessionState {
  const name = stageIndex < 4 ? "preparing" : stageIndex === 4 ? "downloading" : stageIndex < 8 ? "launching" : "running";
  return applyPhase(session, { taskId: session.taskId, phase: name, stageIndex, download }, at);
}

const dl = (bytes: number, totalBytes: number | null, done = 0, total: number | null = 10) => ({ done, total, bytes, totalBytes, speedBps: 4_200_000 });

describe("会话进度：九阶段区间", () => {
  const s0 = startSession("生存", "launch-1", ACCOUNT, T0, null);

  it("各阶段起点：0 / 0.05 / 0.1 / 0.2 / 0.3 / 0.75 / 0.83 / 0.91 / 1，下标 9 越界", () => {
    expect(s0).toMatchObject({ phase: "preparing", progress: 0, stageIndex: 0, accountName: "Steve" });
    expect([1, 2, 3, 4, 5, 6, 7].map((i) => phase(s0, i).progress)).toEqual([0.05, 0.1, 0.2, 0.3, 0.75, 0.83, 0.91]);
    expect(phase(s0, 3).phase).toBe("preparing");
    expect(phase(s0, 4).phase).toBe("downloading");
    expect(phase(s0, 6).phase).toBe("launching");
    expect(stageProgress(8, null)).toBe(1);
    expect(() => stageProgress(9, null)).toThrow("阶段下标 9 超出九阶段表");
  });

  it("阶段 4 按字节线性推进：一半字节 = 0.3 + 0.45 × 0.5", () => {
    expect(phase(s0, 4, dl(500, 1000)).progress).toBeCloseTo(0.525, 10);
    // 声明大小未知时退回文件数比例
    expect(phase(s0, 4, dl(999, null, 4, 10)).progress).toBeCloseTo(0.3 + 0.45 * 0.4, 10);
    // 有效字节越过声明大小时封顶，不越过阶段 5 的起点
    expect(phase(s0, 4, dl(1500, 1000)).progress).toBeCloseTo(0.75, 10);
  });

  it("单调不减：更小的阶段下标与回落的字节都不让进度倒退", () => {
    let s = phase(s0, 4, dl(800, 1000));
    const high = s.progress;
    s = phase(s, 4, dl(100, 1000));
    expect(s.progress).toBe(high);
    s = phase(s, 1);
    expect(s).toMatchObject({ stageIndex: 4, phase: "downloading", progress: high });
  });

  it("下载阶段之前的下载进度（启动前命令先下的 Java）离开那一步就作废，不带进下载阶段；下载阶段的那份留到之后", () => {
    const java = phase(phase(s0, 2), 2, dl(1000, 1000, 3, 3));
    expect(java.download).toEqual(dl(1000, 1000, 3, 3));
    // 同一步里不带下载的事件照旧留着
    expect(phase(java, 2).download).toEqual(dl(1000, 1000, 3, 3));
    const downloading = phase(phase(java, 3), 4);
    expect(downloading).toMatchObject({ stageIndex: 4, download: null, progress: 0.3 });
    expect(phase(java, 4)).toMatchObject({ download: null, progress: 0.3 });
    const files = phase(downloading, 4, dl(500, 1000, 4, 10));
    expect(phase(files, 5).download).toEqual(dl(500, 1000, 4, 10));
  });

  it("没有缺失文件时从阶段 3 直接跳到 5：进度从 0.2 跳到 0.75", () => {
    const s = phase(phase(s0, 3), 5);
    expect(s).toMatchObject({ stageIndex: 5, phase: "launching", progress: 0.75 });
  });

  it("加载阶段百分比封顶 99%，只有运行才算 100%", () => {
    expect(percent(0.995, true)).toBe("99%");
    expect(percent(0.999, true)).toBe("99%");
    expect(percent(0.5, true)).toBe("50%");
    const running = sessionLaunched(phase(s0, 7), "launch-1", T0 + 9000);
    expect(running).toMatchObject({ phase: "running", progress: 1, stageIndex: 8, runningSince: T0 + 9000 });
  });

  it("别的启动的阶段事件原样丢弃", () => {
    const stale = applyPhase(s0, { taskId: "launch-0", phase: "launching", stageIndex: 7, download: null }, T0);
    expect(stale).toBe(s0);
  });
});

describe("准备阶段的提醒数", () => {
  const line = (level: LogLine["level"], source: LogLine["source"], text: string): LogLine => ({ at: T0, level, source, text });

  it("加载期间启动器的 warn 行记到当前阶段；游戏输出、info 与 error 行不算；运行之后不再计", () => {
    let s = startSession("生存", "launch-1", ACCOUNT, T0, null);
    expect(s.stageWarnings).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 0]);
    s = appendSessionLogs(s, "生存", [line("warn", "launcher", "游戏路径含有非 ASCII 字符"), line("info", "launcher", "验证账户"), line("warn", "game", "x")]);
    s = phase(s, 2);
    s = appendSessionLogs(s, "生存", [line("warn", "launcher", "内存设置超过物理内存的一半"), line("warn", "launcher", "Mod 加载器版本较旧"), line("error", "launcher", "e")]);
    expect(s.stageWarnings).toEqual([1, 0, 2, 0, 0, 0, 0, 0, 0]);
    s = sessionLaunched(s, "launch-1", T0 + 1000);
    s = appendSessionLogs(s, "生存", [line("warn", "launcher", "运行中的提醒不属于任何加载阶段")]);
    expect(s.stageWarnings).toEqual([1, 0, 2, 0, 0, 0, 0, 0, 0]);
    expect(s.logs).toHaveLength(7);
  });

  it("别的实例的日志不记", () => {
    const s = startSession("生存", "launch-1", ACCOUNT, T0, null);
    expect(appendSessionLogs(s, "创造", [line("warn", "launcher", "x")])).toBe(s);
  });
});

describe("会话退出", () => {
  const running = sessionLaunched(startSession("生存", "launch-1", ACCOUNT, T0, null), "launch-1", T0 + 1000);

  it("玩家结束的永远不判崩溃，即使退出码非 0", () => {
    const s = sessionExited(running, { versionId: "生存", crashed: true, killed: true }, T0 + 5000);
    expect(s).toMatchObject({ phase: "stopped", stopReason: "killed", crash: null });
  });

  it("崩溃进入 crashed，线索待读；正常退出为 exited", () => {
    expect(sessionExited(running, { versionId: "生存", crashed: true, killed: false }, T0 + 5000)).toMatchObject({ phase: "crashed", crash: { status: "pending" } });
    expect(sessionExited(running, { versionId: "生存", crashed: false, killed: false }, T0 + 5000)).toMatchObject({ phase: "stopped", stopReason: "exited" });
  });

  it("别的实例的退出事件不影响会话", () => {
    expect(sessionExited(running, { versionId: "创造", crashed: true, killed: false }, T0)).toBe(running);
  });
});

describe("从后端找回的会话", () => {
  const times = { startedAt: T0 - 60_000, runningSince: T0 - 51_000 };

  it("直接是运行态：时长从后端记下的进程起来时刻算，阶段起点是此刻", () => {
    const s = reattachedSession("生存", "reattach-1", ACCOUNT, times, T0);
    expect(s).toMatchObject({
      instanceId: "生存",
      taskId: "reattach-1",
      accountUuid: "u-1",
      accountName: "Steve",
      accountKind: "microsoft",
      quickPlay: null,
      phase: "running",
      stageIndex: 8,
      progress: 1,
      startedAt: T0 - 60_000,
      runningSince: T0 - 51_000,
      phaseSince: T0,
      logs: [],
      reattached: true,
    });
    // 找回之前已经跑了 51 秒，再过 9 秒正好满 1 分钟
    expect(sessionPlayedMinutes(s, T0 + 8_999)).toBe(0);
    expect(sessionPlayedMinutes(s, T0 + 9_000)).toBe(1);
    expect(startSession("生存", "launch-1", ACCOUNT, T0, null).reattached).toBe(false);
  });

  it("退出照常结算，运行起点保持后端给的那一刻", () => {
    const s = reattachedSession("生存", "reattach-1", ACCOUNT, times, T0);
    expect(sessionExited(s, { versionId: "生存", crashed: true, killed: false }, T0 + 5000)).toMatchObject({ phase: "crashed", runningSince: T0 - 51_000, crash: { status: "pending" } });
    expect(sessionExited(s, { versionId: "生存", crashed: false, killed: true }, T0 + 5000)).toMatchObject({ phase: "stopped", stopReason: "killed", phaseSince: T0 + 5000 });
  });
});

describe("找回的会话垫上日志文件的尾部", () => {
  const at = (i: number) => T0 + i;
  const line = (i: number, text = `第 ${i} 行`): LogLine => ({ at: at(i), level: "info", source: "game", text });
  const base = () => reattachedSession("生存", "reattach-1", ACCOUNT, { startedAt: T0, runningSince: T0 }, T0);

  it("推来的新行接在文件尾部后面；读文件期间推来、文件里也有的那几行只留一份", () => {
    const live = appendSessionLogs(base(), "生存", [line(3), line(4), line(5)]);
    const s = backfillSessionLogs(live, "reattach-1", [line(1), line(2), line(3), line(4)]);
    expect(s.logs.map((l) => l.at)).toEqual([at(1), at(2), at(3), at(4), at(5)]);
  });

  it("没有重合时整段垫上；同一时刻同一正文才算同一行", () => {
    const live = appendSessionLogs(base(), "生存", [line(4, "同一时刻的另一行"), line(5)]);
    const s = backfillSessionLogs(live, "reattach-1", [line(3), line(4)]);
    expect(s.logs.map((l) => l.text)).toEqual(["第 3 行", "第 4 行", "同一时刻的另一行", "第 5 行"]);
  });

  it("内存里还没有新行时就是文件尾部本身", () => {
    expect(backfillSessionLogs(base(), "reattach-1", [line(1), line(2)]).logs).toEqual([line(1), line(2)]);
  });

  it("合并后只留最近 SESSION_LOG_LIMIT 行，丢的是文件里更早的", () => {
    const earlier = Array.from({ length: SESSION_LOG_LIMIT }, (_, i) => line(i));
    const live = appendSessionLogs(base(), "生存", [line(SESSION_LOG_LIMIT), line(SESSION_LOG_LIMIT + 1)]);
    const s = backfillSessionLogs(live, "reattach-1", earlier);
    expect(s.logs).toHaveLength(SESSION_LOG_LIMIT);
    expect(s.logs[0].at).toBe(at(2));
    expect(s.logs.at(-1)?.at).toBe(at(SESSION_LOG_LIMIT + 1));
  });

  it("会话已换成别的一局，或文件里一行都没有：原样返回", () => {
    const s = base();
    expect(backfillSessionLogs(s, "reattach-0", [line(1)])).toBe(s);
    expect(backfillSessionLogs(s, "reattach-1", [])).toBe(s);
  });
});

/** 状态容器里恰好一条会话时取出它。 */
function only(store: LauncherStore): SessionState {
  const list = store.getState().sessions;
  if (list.length !== 1) throw new Error(`应恰有一条会话，实际 ${list.length} 条`);
  return list[0];
}

const exitOf = (sessionId: string, versionId: string, patch: Partial<GameExitEvent> = {}): GameExitEvent => ({
  session_id: sessionId,
  version_id: versionId,
  exit_code: 0,
  crashed: false,
  killed: false,
  duration_ms: 60_000,
  ...patch,
});

describe("会话：状态容器里的启动与结束", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    resetRecorder(ipc);
    bootOverrides(ipc);
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  async function launching() {
    const launched = deferred<{ pid: number | null }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    const store = await startedStore();
    const pending = store.actions.launch("生存");
    await settle();
    return { store, launched, pending, taskId: only(store).taskId };
  }

  it("点启动后进入 preparing，阶段事件推进进度，launch_game 返回后进入运行", async () => {
    const { store, launched, pending, taskId } = await launching();
    expect(callsOf(ipc, "launch_game")).toEqual([{ taskId, versionId: "生存", accountUuid: "00000000-0000-0000-0000-00000000a001", offlineFallback: false, skipPreLaunch: false, offlineName: null, quickPlay: null }]);
    expect(only(store)).toMatchObject({ instanceId: "生存", phase: "preparing", progress: 0 });

    emit(LAUNCH_PHASE_EVENT, { task_id: taskId, phase: "downloading", stage_index: 4, download: { total: 480, finished: 120, bytes: 250, total_bytes: 1000, speed: 4_200_000 } } satisfies LaunchPhaseEvent);
    expect(only(store)).toMatchObject({ phase: "downloading", download: { done: 120, total: 480 } });
    expect(only(store).progress).toBeCloseTo(0.3 + 0.45 * 0.25, 10);

    launched.resolve({ pid: 4242 });
    await pending;
    expect(only(store)).toMatchObject({ phase: "running", progress: 1 });
    store.stop();
  });

  it("launch_game 返回前推来的启动器提醒与游戏输出按会话 id 落进加载中的那一局", async () => {
    const { store, taskId } = await launching();
    emit(GAME_LOG_EVENT, {
      session_id: taskId,
      version_id: "生存",
      lines: [
        { at: T0, source: "launcher", level: "warn", text: "游戏路径含有非 ASCII 字符" },
        { at: T0 + 1, source: "game", level: "info", text: "[main/INFO]: Loading Minecraft" },
      ],
    } satisfies GameLogEvent);
    expect(only(store)).toMatchObject({ phase: "preparing", stageWarnings: [1, 0, 0, 0, 0, 0, 0, 0, 0] });
    expect(only(store).logs.map((l) => l.text)).toEqual(["游戏路径含有非 ASCII 字符", "[main/INFO]: Loading Minecraft"]);
    store.stop();
  });

  it("别的会话 id 的阶段、日志与退出事件原样丢弃，即使实例相同", async () => {
    const { store, taskId } = await launching();
    const before = only(store);
    emit(LAUNCH_PHASE_EVENT, { task_id: "launch-old", phase: "launching", stage_index: 7 } satisfies LaunchPhaseEvent);
    emit(GAME_LOG_EVENT, { session_id: "launch-old", version_id: "生存", lines: [{ at: T0, source: "game", level: "info", text: "上一局的输出" }] } satisfies GameLogEvent);
    emit(GAME_EXIT_EVENT, exitOf("launch-old", "生存", { exit_code: 1, crashed: true }));
    await settle();
    expect(store.getState().sessions).toEqual([before]);
    expect(only(store)).toBe(before);
    expect(only(store).taskId).toBe(taskId);
    store.stop();
  });

  it("正常退出后停留 1500 ms 再拿掉这一条", async () => {
    const { store, launched, pending, taskId } = await launching();
    launched.resolve({ pid: 1 });
    await pending;
    emit(GAME_EXIT_EVENT, exitOf(taskId, "生存"));
    expect(only(store)).toMatchObject({ phase: "stopped", stopReason: "exited" });
    await vi.advanceTimersByTimeAsync(1499);
    expect(store.getState().sessions).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(store.getState().sessions).toEqual([]);
    store.stop();
  });

  it("加载中结束 = 用这次启动的 taskId 取消，不调 stop_game", async () => {
    const { store, launched, pending, taskId } = await launching();
    ipc.overrides.set("cancel_task", () => {
      launched.reject(cancelledError());
      return true;
    });
    await store.actions.stop(taskId);
    await pending;
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId }]);
    expect(callsOf(ipc, "stop_game")).toEqual([]);
    expect(only(store)).toMatchObject({ phase: "stopped", stopReason: "cancelled" });
    store.stop();
  });

  it("运行中结束 = 带会话 id 的 stop_game；退出事件带 killed 即为已结束，不弹崩溃", async () => {
    const { store, launched, pending, taskId } = await launching();
    launched.resolve({ pid: 1 });
    await pending;
    ipc.overrides.set("stop_game", () => {
      emit(GAME_EXIT_EVENT, exitOf(taskId, "生存", { exit_code: 1, crashed: true, killed: true, duration_ms: 5000 }));
      return null;
    });
    await store.actions.stop(taskId);
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: taskId }]);
    expect(callsOf(ipc, "cancel_task")).toEqual([]);
    expect(only(store)).toMatchObject({ phase: "stopped", stopReason: "killed" });
    expect(store.getState().toasts.filter((t) => t.tone === "error")).toEqual([]);
    store.stop();
  });

  it("结束一个查不到的会话 id 是空操作", async () => {
    const { store, launched, pending } = await launching();
    launched.resolve({ pid: 1 });
    await pending;
    await store.actions.stop("launch-old");
    expect(callsOf(ipc, "stop_game")).toEqual([]);
    expect(callsOf(ipc, "cancel_task")).toEqual([]);
    expect(only(store)).toMatchObject({ phase: "running" });
    store.stop();
  });

  it("取消到达时启动刚好完成：cancel_task 返回 false 且已在运行，改为 stop_game", async () => {
    const { store, launched, pending, taskId } = await launching();
    ipc.overrides.set("cancel_task", async () => {
      launched.resolve({ pid: 1 });
      await pending;
      return false;
    });
    ipc.overrides.set("stop_game", () => {
      emit(GAME_EXIT_EVENT, exitOf(taskId, "生存", { killed: true, duration_ms: 10 }));
      return null;
    });
    await store.actions.stop(taskId);
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: taskId }]);
    expect(only(store)).toMatchObject({ phase: "stopped", stopReason: "killed" });
    store.stop();
  });

  it("10 秒内进程没有结束时以错误结束，会话保持原状", async () => {
    const { store, launched, pending, taskId } = await launching();
    launched.resolve({ pid: 1 });
    await pending;
    ipc.overrides.set("stop_game", () => null);
    const stopping = store.actions.stop(taskId);
    const outcome = stopping.then(
      () => "resolved",
      (e: Error) => e.message,
    );
    await vi.advanceTimersByTimeAsync(10_000);
    expect(await outcome).toBe("10 秒内游戏进程没有结束");
    expect(only(store)).toMatchObject({ phase: "running" });
    store.stop();
  });

  it("启动失败码进入 failed 并发失败通知，操作是修复动作的第一个按钮", async () => {
    const { store, launched, pending, taskId } = await launching();
    launched.reject({ code: "java_missing", message: "找不到 Java 21", detail: { major: 21, mc_version: "1.21.1", causes: [] } });
    await pending;
    expect(only(store)).toMatchObject({ phase: "failed", failure: { code: "java_missing", params: { major: 21, mc_version: "1.21.1" } } });
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    expect(toast).toMatchObject({ title: "「生存」启动失败", body: "未找到 Java 21", action: { label: "下载 Java 21" } });
    expect(() => store.actions.failureFix("launch-old", "retry")).toThrow("会话 launch-old 不是启动失败的会话");
    expect(store.actions.failureFix(taskId, "open_logs")).toEqual({ to: { page: "instance", id: "生存", tab: "logs" } });
    store.stop();
  });

  it("不是失败码的启动错误：只拿掉这一局的乐观会话，原样抛出", async () => {
    const { store, launched, pending } = await launching();
    launched.reject({ code: "io", message: "拒绝访问。 (os error 5)" });
    await expect(pending).rejects.toMatchObject({ code: "io" });
    expect(store.getState().sessions).toEqual([]);
    store.stop();
  });
});

describe("会话：几局并存", () => {
  let current: LauncherStore | null = null;
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    resetRecorder(ipc);
    bootOverrides(ipc);
    ipc.overrides.set("last_crash", () => null);
  });
  afterEach(() => {
    current?.stop();
    current = null;
    vi.useRealTimers();
  });

  async function boot(): Promise<LauncherStore> {
    current = await startedStore();
    return current;
  }

  /** launch_game 按实例各挂一个 deferred，由用例逐个放行。 */
  function launches(): Map<string, Deferred<{ pid: number | null }>> {
    const pending = new Map<string, Deferred<{ pid: number | null }>>();
    ipc.overrides.set("launch_game", (args) => {
      const d = deferred<{ pid: number | null }>();
      pending.set(String(args.versionId), d);
      return d.promise;
    });
    return pending;
  }

  const shape = (store: LauncherStore) => store.getState().sessions.map((s) => [s.instanceId, s.phase]);

  it("A 停在崩溃卡时启动 B：A 那条还在；再启动 A 时只换掉 A 自己的结束态，B 的失败卡留着", async () => {
    const pending = launches();
    const store = await boot();
    const startA = store.actions.launch("生存");
    await settle();
    pending.get("生存")?.resolve({ pid: 1 });
    await startA;
    const a = only(store).taskId;
    emit(GAME_EXIT_EVENT, exitOf(a, "生存", { exit_code: 1, crashed: true }));
    await settle();
    expect(shape(store)).toEqual([["生存", "crashed"]]);

    const startB = store.actions.launch("创造");
    await settle();
    expect(store.getState().launchPrompt).toBeNull();
    expect(shape(store)).toEqual([
      ["生存", "crashed"],
      ["创造", "preparing"],
    ]);
    pending.get("创造")?.reject({ code: "java_missing", message: "找不到 Java 21", detail: { major: 21, mc_version: "1.21.1", causes: [] } });
    await startB;
    expect(shape(store)).toEqual([
      ["生存", "crashed"],
      ["创造", "failed"],
    ]);

    void store.actions.launch("生存");
    await settle();
    expect(shape(store)).toEqual([
      ["创造", "failed"],
      ["生存", "preparing"],
    ]);
    expect(store.getState().sessions[1].taskId).not.toBe(a);
  });

  it("停留计时各算各的：先退出的那条到点先拿掉，后开的一局不受影响", async () => {
    const pending = launches();
    const store = await boot();
    const startA = store.actions.launch("生存");
    await settle();
    pending.get("生存")?.resolve({ pid: 1 });
    await startA;
    emit(GAME_EXIT_EVENT, exitOf(only(store).taskId, "生存"));

    await vi.advanceTimersByTimeAsync(1000);
    const startB = store.actions.launch("创造");
    await settle();
    expect(shape(store)).toEqual([
      ["生存", "stopped"],
      ["创造", "preparing"],
    ]);
    await vi.advanceTimersByTimeAsync(500);
    expect(shape(store)).toEqual([["创造", "preparing"]]);

    pending.get("创造")?.resolve({ pid: 2 });
    await startB;
    emit(GAME_EXIT_EVENT, exitOf(only(store).taskId, "创造"));
    await vi.advanceTimersByTimeAsync(1499);
    expect(shape(store)).toEqual([["创造", "stopped"]]);
    await vi.advanceTimersByTimeAsync(1);
    expect(store.getState().sessions).toEqual([]);
  });

  it("别的实例在跑时点启动隔离的实例：不弹确认、不结束那一局，两局并存", async () => {
    bootOverrides(ipc, { instances: [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })] });
    const pending = launches();
    const store = await boot();
    const startA = store.actions.launch("生存");
    await settle();
    pending.get("生存")?.resolve({ pid: 1 });
    await startA;

    const startB = store.actions.launch("创造");
    await settle();
    expect(store.getState().launchPrompt).toBeNull();
    expect(shape(store)).toEqual([
      ["生存", "running"],
      ["创造", "preparing"],
    ]);
    pending.get("创造")?.resolve({ pid: 2 });
    await startB;
    expect(shape(store)).toEqual([
      ["生存", "running"],
      ["创造", "running"],
    ]);
    expect(callsOf(ipc, "launch_game").map((args) => args.versionId)).toEqual(["生存", "创造"]);
    expect(callsOf(ipc, "stop_game")).toEqual([]);
  });
});
