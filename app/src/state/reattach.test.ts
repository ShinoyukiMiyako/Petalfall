// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ACTION_ERROR } from "../copy/flows";
import type { LaunchLogDto } from "../ipc/diagnostics";
import { GAME_EXIT_EVENT, GAME_LOG_EVENT, type GameExitEvent, type GameLogEvent, type LogLineDto, type RunningGameDto } from "../ipc/launch";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, deferred, emit, instanceDto, resetRecorder, runningGameInfo, settle, startedStore } from "../test/launcher";
import type { SessionState } from "./session";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const GAME = runningGameInfo();
/** 同时接回的另一局：「创造」，pid 与创建时刻都不同，会话 id 跟着不同。 */
const OTHER = runningGameInfo({
  session_id: "reattach-5151-133000000000000001",
  version_id: "创造",
  pid: 5151,
  started_at: 1_719_999_500_000,
  running_since: 1_719_999_504_000,
});

const exit = (game: { session_id: string; version_id: string }, patch: Partial<GameExitEvent> = {}): GameExitEvent => ({
  session_id: game.session_id,
  version_id: game.version_id,
  exit_code: 0,
  crashed: false,
  killed: false,
  duration_ms: 60_000,
  ...patch,
});
const gameLine = (at: number, text: string): LogLineDto => ({ at, source: "game", level: "info", text });
const launchLog = (lines: LogLineDto[], startedAt = GAME.started_at): LaunchLogDto => ({ path: "D:/Games/.minecraft/versions/生存/logs/latest.log", started_at: startedAt, lines, omitted: 0, ended: null });

let store: LauncherStore | null = null;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  resetRecorder(ipc);
  ipc.overrides.set("last_launch_log", () => null);
});
afterEach(() => {
  store?.stop();
  store = null;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

async function boot(runningGame: RunningGameDto): Promise<LauncherStore> {
  bootOverrides(ipc, { runningGame });
  store = await startedStore();
  return store;
}

function toasts(s: LauncherStore): [string, string, string | undefined][] {
  return s.getState().toasts.map((t) => [t.tone, t.title, t.body]);
}

/** 状态容器里恰好一条会话时取出它。 */
function only(s: LauncherStore): SessionState {
  const list = s.getState().sessions;
  if (list.length !== 1) throw new Error(`应恰有一条会话，实际 ${list.length} 条`);
  return list[0];
}

const shape = (s: LauncherStore) => s.getState().sessions.map((x) => [x.instanceId, x.taskId, x.phase]);

describe("开机找回运行中的游戏", () => {
  it("关闭前启动的一局：建运行态会话，会话 id 用后端给的，时长从后端记下的进程起来时刻算，发一条接回通知", async () => {
    const s = await boot({ games: [GAME], broken_records: [] });
    expect(callsOf(ipc, "running_game")).toEqual([{}]);
    expect(only(s)).toMatchObject({
      instanceId: "生存",
      taskId: "reattach-4242-133000000000000000",
      phase: "running",
      stageIndex: 8,
      progress: 1,
      startedAt: 1_719_999_000_000,
      runningSince: 1_719_999_009_000,
      phaseSince: T0,
      accountUuid: "00000000-0000-0000-0000-00000000a001",
      accountName: "Steve",
      accountKind: "microsoft",
      quickPlay: null,
      reattached: true,
    });
    expect(toasts(s)).toEqual([["info", "已重新连接仍在运行的「生存」", undefined]]);
  });

  it("接回的一局能结束：带它的会话 id 走 stop_game 而不是取消，退出事件把会话结算为已结束", async () => {
    const s = await boot({ games: [GAME], broken_records: [] });
    ipc.overrides.set("stop_game", () => {
      emit(GAME_EXIT_EVENT, exit(GAME, { exit_code: 1, crashed: true, killed: true }));
      return null;
    });
    await s.actions.stop(GAME.session_id);
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: "reattach-4242-133000000000000000" }]);
    expect(callsOf(ipc, "cancel_task")).toEqual([]);
    expect(only(s)).toMatchObject({ phase: "stopped", stopReason: "killed", runningSince: 1_719_999_009_000 });
  });

  it("接回的一局崩溃：会话进入 crashed，照常读崩溃报告并发崩溃通知", async () => {
    const s = await boot({ games: [GAME], broken_records: [] });
    ipc.overrides.set("last_crash", () => null);
    emit(GAME_EXIT_EVENT, exit(GAME, { exit_code: 1, crashed: true }));
    await settle();
    expect(only(s)).toMatchObject({ phase: "crashed", crash: { status: "unavailable" } });
    expect(callsOf(ipc, "last_crash")).toEqual([{ versionId: "生存" }]);
    expect(toasts(s).map(([tone, title]) => [tone, title])).toEqual([
      ["info", "已重新连接仍在运行的「生存」"],
      ["error", "「生存」已崩溃"],
    ]);
  });

  it("渲染进程重载后找回的一局（不是接回的）：照样建运行态会话、沿用它启动时的会话 id，不发接回通知；外置登录账户按账户 DTO 的同一套映射", async () => {
    const account = { uuid: "u-2", name: "Alex", account_type: "authlib_injector" as const };
    const s = await boot({ games: [runningGameInfo({ session_id: "launch-m3x0-7", reattached: false, account })], broken_records: [] });
    expect(only(s)).toMatchObject({ taskId: "launch-m3x0-7", phase: "running", accountUuid: "u-2", accountName: "Alex", accountKind: "authlib", reattached: true });
    expect(s.getState().toasts).toEqual([]);
  });

  it("没有运行中的游戏：不建会话、不发通知", async () => {
    const s = await boot({ games: [], broken_records: [] });
    expect(s.getState().sessions).toEqual([]);
    expect(s.getState().toasts).toEqual([]);
  });

  it("账户类型不在契约里：一局都不建，按找回失败报错", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const account = { uuid: "u-3", name: "Herobrine", account_type: "littleskin" as never };
    const s = await boot({ games: [GAME, runningGameInfo({ ...OTHER, account })], broken_records: [] });
    expect(s.getState().sessions).toEqual([]);
    expect(toasts(s)).toEqual([["error", ACTION_ERROR.recoverGame, "未知的账户类型：littleskin"]]);
  });

  it("查询失败：发 error 通知，首查的切片照常就绪，不建会话", async () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => undefined);
    bootOverrides(ipc);
    ipc.overrides.set("running_game", () => {
      throw { code: "io", message: "记录目录读不出来" };
    });
    store = await startedStore();
    expect(store.getState().sessions).toEqual([]);
    expect(toasts(store)).toEqual([["error", ACTION_ERROR.recoverGame, "记录目录读不出来"]]);
    expect(Object.values(store.getState().status).map((st) => st.kind)).toEqual(["ready", "ready", "ready", "ready", "ready", "ready"]);
    expect(errors).toHaveBeenCalledWith(ACTION_ERROR.recoverGame, expect.objectContaining({ code: "io" }));
  });
});

describe("开机接回两局", () => {
  it("逐局建运行态会话，按后端给的先后排，会话 id 各用各的；各发一条接回通知、各垫各的日志", async () => {
    const s = await boot({ games: [GAME, OTHER], broken_records: [] });
    expect(shape(s)).toEqual([
      ["生存", "reattach-4242-133000000000000000", "running"],
      ["创造", "reattach-5151-133000000000000001", "running"],
    ]);
    expect(s.getState().sessions.map((x) => x.runningSince)).toEqual([1_719_999_009_000, 1_719_999_504_000]);
    expect(toasts(s)).toEqual([
      ["info", "已重新连接仍在运行的「生存」", undefined],
      ["info", "已重新连接仍在运行的「创造」", undefined],
    ]);
    expect(callsOf(ipc, "last_launch_log")).toEqual([{ versionId: "生存" }, { versionId: "创造" }]);
  });

  it("游戏输出按 session_id 落进各自那一局", async () => {
    const s = await boot({ games: [GAME, OTHER], broken_records: [] });
    emit(GAME_LOG_EVENT, { session_id: OTHER.session_id, version_id: "创造", lines: [gameLine(T0, "[Server thread/INFO]: 创造的输出")] } satisfies GameLogEvent);
    emit(GAME_LOG_EVENT, { session_id: GAME.session_id, version_id: "生存", lines: [gameLine(T0 + 1, "[Server thread/INFO]: 生存的输出")] } satisfies GameLogEvent);
    expect(s.getState().sessions.map((x) => x.logs.map((l) => l.text))).toEqual([["[Server thread/INFO]: 生存的输出"], ["[Server thread/INFO]: 创造的输出"]]);
  });

  it("一局退出，另一局还在运行；停留到点后只拿掉退出的那一条", async () => {
    const s = await boot({ games: [GAME, OTHER], broken_records: [] });
    const other = s.getState().sessions[1];
    emit(GAME_EXIT_EVENT, exit(GAME));
    expect(shape(s)).toEqual([
      ["生存", "reattach-4242-133000000000000000", "stopped"],
      ["创造", "reattach-5151-133000000000000001", "running"],
    ]);
    expect(s.getState().sessions[1]).toBe(other);
    await vi.advanceTimersByTimeAsync(1500);
    expect(shape(s)).toEqual([["创造", "reattach-5151-133000000000000001", "running"]]);
  });

  it("逐局结束：只给 stop_game 那一局的会话 id，另一局不受影响", async () => {
    const s = await boot({ games: [GAME, OTHER], broken_records: [] });
    ipc.overrides.set("stop_game", (args) => {
      const target = [GAME, OTHER].find((g) => g.session_id === args.sessionId);
      if (target !== undefined) emit(GAME_EXIT_EVENT, exit(target, { exit_code: 1, crashed: true, killed: true }));
      return null;
    });
    await s.actions.stop(OTHER.session_id);
    expect(callsOf(ipc, "stop_game")).toEqual([{ sessionId: "reattach-5151-133000000000000001" }]);
    expect(s.getState().sessions.map((x) => [x.instanceId, x.phase])).toEqual([
      ["生存", "running"],
      ["创造", "stopped"],
    ]);
  });

  it("两局都在运行：再点其中一局的实例不重复启动；用同一微软账户点第三个隔离的实例挂同号确认，点名最早开的那一局", async () => {
    bootOverrides(ipc, {
      runningGame: { games: [GAME, OTHER], broken_records: [] },
      accounts: [accountDto({ uuid: GAME.account.uuid, name: "Steve", account_type: "microsoft" })],
      instances: [instanceDto("生存"), instanceDto("创造"), instanceDto("冒险", { isolated: true })],
    });
    const s = await startedStore();
    store = s;
    await s.actions.launch("生存");
    expect(s.getState().launchPrompt).toBeNull();
    await s.actions.launch("冒险");
    expect(s.getState().launchPrompt).toEqual({ instanceId: "冒险", sharedWith: "生存", accountName: "Steve", quickPlay: null , skipPreLaunch: false });
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });
});

describe("找回与玩家操作、退出事件的先后", () => {
  it("查询在路上时玩家点了同一实例的启动：已有活动会话，查询回来不覆盖", async () => {
    const answer = deferred<RunningGameDto>();
    bootOverrides(ipc);
    ipc.overrides.set("running_game", () => answer.promise);
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    store = await startedStore();
    void store.actions.launch("生存");
    await settle();
    const launching = only(store);
    expect(launching).toMatchObject({ instanceId: "生存", phase: "preparing", reattached: false });

    answer.resolve({ games: [GAME], broken_records: [] });
    await settle();
    expect(store.getState().sessions).toEqual([launching]);
    expect(store.getState().toasts).toEqual([]);
  });

  it("查询在路上时玩家点了另一个实例的启动：查询回来照样接回这一局，两条并存", async () => {
    const answer = deferred<RunningGameDto>();
    bootOverrides(ipc);
    ipc.overrides.set("running_game", () => answer.promise);
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    store = await startedStore();
    void store.actions.launch("创造");
    await settle();
    const launching = only(store);

    answer.resolve({ games: [GAME], broken_records: [] });
    await settle();
    expect(store.getState().sessions[0]).toBe(launching);
    expect(store.getState().sessions.map((x) => [x.instanceId, x.phase])).toEqual([
      ["创造", "preparing"],
      ["生存", "running"],
    ]);
  });

  it("查询在路上时这一局退出了：查询回来不再建运行态，否则会一直卡在运行中；另一局照样接回", async () => {
    const answer = deferred<RunningGameDto>();
    bootOverrides(ipc);
    ipc.overrides.set("running_game", () => answer.promise);
    store = await startedStore();
    emit(GAME_EXIT_EVENT, exit(GAME));
    answer.resolve({ games: [GAME, OTHER], broken_records: [] });
    await settle();
    expect(shape(store)).toEqual([["创造", "reattach-5151-133000000000000001", "running"]]);
    expect(toasts(store)).toEqual([["info", "已重新连接仍在运行的「创造」", undefined]]);
  });
});

describe("读不出的游戏记录", () => {
  it("改名留存了：warning 通知写移到了哪里与补不上的东西，「复制错误信息」带原文与两个路径", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const broken = { path: "D:/Games/data/running-game.json", moved_to: "D:/Games/data/running-game.broken.json", message: "expected value at line 1 column 1" };
    const s = await boot({ games: [], broken_records: [broken] });
    expect(toasts(s)).toEqual([
      ["warning", "无法读取上次关闭时运行中的游戏记录", "记录已移至 D:/Games/data/running-game.broken.json。该次游戏的游玩时长与崩溃诊断将不会补记"],
    ]);
    const action = s.getState().toasts[0].action;
    if (action === undefined || !("run" in action)) throw new Error("通知没有可执行的操作");
    expect(action.label).toBe("复制错误信息");
    await action.run();
    expect(writeText).toHaveBeenCalledWith("expected value at line 1 column 1\nD:/Games/data/running-game.json\nD:/Games/data/running-game.broken.json");
    expect(warn).toHaveBeenCalledWith("expected value at line 1 column 1", broken);
  });

  it("改名也失败了：正文说未能移走、仍在原处，复制的只有原文与原路径；同时接回的游戏照常建会话", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const broken = { path: "D:/Games/data/running-game.json", moved_to: null, message: "拒绝访问。 (os error 5)" };
    const s = await boot({ games: [runningGameInfo({ version_id: "创造" })], broken_records: [broken] });
    expect(toasts(s)).toEqual([
      ["warning", "无法读取上次关闭时运行中的游戏记录", "记录未能移走，仍在 D:/Games/data/running-game.json。该次游戏的游玩时长与崩溃诊断将不会补记"],
      ["info", "已重新连接仍在运行的「创造」", undefined],
    ]);
    const action = s.getState().toasts[0].action;
    if (action === undefined || !("run" in action)) throw new Error("通知没有可执行的操作");
    await action.run();
    expect(writeText).toHaveBeenCalledWith("拒绝访问。 (os error 5)\nD:/Games/data/running-game.json");
    expect(only(s)).toMatchObject({ instanceId: "创造", phase: "running" });
  });

  it("旧位置与新目录各有一份读不出：逐份各发一条 warning 通知", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const legacy = { path: "D:/Games/data/running-game.json", moved_to: "D:/Games/data/running-game.broken.json", message: "expected value at line 1 column 1" };
    const dir = { path: "D:/Games/data/running-games/5151-133000000000000001.json", moved_to: "D:/Games/data/running-games/5151-133000000000000001.broken.json", message: "missing field `process`" };
    const s = await boot({ games: [], broken_records: [legacy, dir] });
    expect(toasts(s)).toEqual([
      ["warning", "无法读取上次关闭时运行中的游戏记录", "记录已移至 D:/Games/data/running-game.broken.json。该次游戏的游玩时长与崩溃诊断将不会补记"],
      ["warning", "无法读取上次关闭时运行中的游戏记录", "记录已移至 D:/Games/data/running-games/5151-133000000000000001.broken.json。该次游戏的游玩时长与崩溃诊断将不会补记"],
    ]);
  });
});

describe("找回的会话垫上之前的日志", () => {
  it("读到这一局的会话日志：尾部垫在前面，读的期间推来的新行接在后面，重合的只留一份", async () => {
    const log = deferred<LaunchLogDto | null>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    const s = await boot({ games: [GAME], broken_records: [] });
    expect(callsOf(ipc, "last_launch_log")).toEqual([{ versionId: "生存" }]);
    expect(only(s).logs).toEqual([]);

    emit(GAME_LOG_EVENT, { session_id: GAME.session_id, version_id: "生存", lines: [gameLine(T0 - 1000, "[Render thread/INFO]: 区块已加载"), gameLine(T0, "[Server thread/INFO]: Saving chunks")] } satisfies GameLogEvent);
    log.resolve(launchLog([gameLine(T0 - 3000, "[main/INFO]: Loading Minecraft"), gameLine(T0 - 2000, "[Render thread/INFO]: 进入世界"), gameLine(T0 - 1000, "[Render thread/INFO]: 区块已加载")]));
    await settle();
    expect(only(s).logs.map((l) => l.text)).toEqual([
      "[main/INFO]: Loading Minecraft",
      "[Render thread/INFO]: 进入世界",
      "[Render thread/INFO]: 区块已加载",
      "[Server thread/INFO]: Saving chunks",
    ]);
  });

  it("读到的会话日志不是这一局的（开始时刻对不上）：不垫，留一条控制台警告", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    ipc.overrides.set("last_launch_log", () => launchLog([gameLine(T0 - 9_000_000, "上一局的输出")], GAME.started_at - 9_000_000));
    const s = await boot({ games: [GAME], broken_records: [] });
    expect(only(s).logs).toEqual([]);
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it("读回来时这一局已收起、同一实例又开了一局：不写进新的那一局", async () => {
    const log = deferred<LaunchLogDto | null>();
    ipc.overrides.set("last_launch_log", () => log.promise);
    ipc.overrides.set("launch_game", () => deferred<never>().promise);
    const s = await boot({ games: [GAME], broken_records: [] });
    emit(GAME_EXIT_EVENT, exit(GAME));
    s.actions.dismissSession(GAME.session_id);
    void s.actions.launch("生存");
    await settle();
    expect(only(s)).toMatchObject({ phase: "preparing", reattached: false, logs: [] });

    log.resolve(launchLog([gameLine(T0 - 3000, "[main/INFO]: Loading Minecraft")]));
    await settle();
    expect(only(s)).toMatchObject({ phase: "preparing", logs: [] });
  });

  it("日志无法读取：会话照样在运行，发一条 error 通知", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    ipc.overrides.set("last_launch_log", () => {
      throw { code: "io", message: "日志文件被占用" };
    });
    const s = await boot({ games: [GAME], broken_records: [] });
    expect(only(s)).toMatchObject({ phase: "running", logs: [] });
    expect(toasts(s)).toEqual([
      ["info", "已重新连接仍在运行的「生存」", undefined],
      ["error", ACTION_ERROR.backfillSessionLog, "日志文件被占用"],
    ]);
  });
});
