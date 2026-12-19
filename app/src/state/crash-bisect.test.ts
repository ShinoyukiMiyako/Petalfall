// @vitest-environment jsdom
// 崩溃排查的前端状态跑在假后端上：订阅与首次查询、从开始到结局、停止、失败、重载后找回，以及不认得的枚举。
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CRASH_BISECT_EVENT, crashBisectStatus, startCrashBisect } from "../ipc/crash-bisect";
import { mockInvoke, resetMocks } from "../ipc/mock";
import { setMockBisectHold, setMockBisectScript } from "../ipc/mock/handlers/crash-bisect";
import { subscribeMockEvent } from "../ipc/mock/events";
import { mockGameDir } from "../ipc/mock/handlers/config";
import { MOCK_MOD_INSTANCE } from "../ipc/mock/handlers/mods";
import { renderWithoutAct, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { callsOf, emit, resetRecorder } from "../test/launcher";
import {
  bisectOutcomeOf,
  dismissBisectOutcome,
  disposeCrashBisect,
  forgetBisectOutcome,
  getCrashBisectState,
  isBisecting,
  startBisect,
  stopBisect,
  useCrashBisect,
  type CrashBisectState,
} from "./crash-bisect";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

/** mock 种子里带 Mod 的 Fabric 实例：启用的 jar 按文件名排是 Sodium、Fabric API、手工放进去的一个。 */
const FABRIC = MOCK_MOD_INSTANCE;
const SODIUM = "AANobbMI-0.5.3.jar";

let view: Rendered | undefined;
/** 探针渲染的次数。 */
let renders = 0;
/** 每条排查事件处理完之后的状态，按先后：渲染会合批，中间的状态要从这里看。 */
let history: CrashBisectState[] = [];
let stopRecording: (() => void) | null = null;

function Probe() {
  useCrashBisect();
  renders += 1;
  return null;
}

/** 第一次用到状态：挂一个读状态的组件，等订阅与查询落定；之后每条事件处理完记一份状态（状态层先订阅，先处理）。 */
async function use() {
  view = renderWithoutAct(createElement(Probe));
  await vi.waitFor(() => expect(getCrashBisectState().ready).toBe(true));
  stopRecording = subscribeMockEvent(CRASH_BISECT_EVENT, () => history.push(getCrashBisectState()));
}

const state = () => getCrashBisectState();
/** 当前游戏目录里这个实例的结局。 */
const outcomeOf = (versionId: string) => bisectOutcomeOf(state(), mockGameDir(), versionId);

beforeEach(() => {
  // test/dom 在加载时打开了 act 环境；状态由假后端按真实时间推送，这里让 React 照浏览器的方式自行调度
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = false;
  resetRecorder(ipc);
  resetMocks();
  renders = 0;
  history = [];
});

afterEach(() => {
  stopRecording?.();
  stopRecording = null;
  view?.unmount();
  view = undefined;
  disposeCrashBisect();
  resetMocks();
});

describe("崩溃排查状态：订阅与查询", () => {
  it("没人用时不订阅也不查询；第一次用到时查一次进行中的排查，再多一处使用不再查", async () => {
    expect(callsOf(ipc, "crash_bisect_status")).toEqual([]);
    await use();
    expect(callsOf(ipc, "crash_bisect_status")).toHaveLength(1);
    expect(state()).toEqual({ ready: true, active: null, outcomes: new Map() });

    const second = renderWithoutAct(createElement(Probe));
    const before = renders;
    await vi.waitFor(() => expect(renders).toBeGreaterThan(before));
    second.unmount();
    expect(callsOf(ipc, "crash_bisect_status")).toHaveLength(1);
  });

  it("渲染进程重载：后端已有进行中的排查，第一次用到时按查询到的快照找回，之后的进度照常接上", async () => {
    setMockBisectHold(true);
    const running = startCrashBisect("bisect-earlier-1", FABRIC);
    // 等它停在第一轮的运行中
    await vi.waitFor(async () => expect(await crashBisectStatus()).toMatchObject({ current: { index: 1, running: true } }));
    resetRecorder(ipc);

    await use();
    expect(callsOf(ipc, "crash_bisect_status")).toHaveLength(1);
    expect(state().active).toMatchObject({ taskId: "bisect-earlier-1", gameDir: mockGameDir(), versionId: FABRIC, stopping: false, snapshot: { phase: "trial", current: { index: 1, kind: "baseline", running: true } } });

    setMockBisectHold(false);
    await running;
    expect(state().active).toBeNull();
    const outcome = outcomeOf(FABRIC);
    expect(outcome).toMatchObject({ kind: "finished", report: { conclusion: { kind: "found", culprits: [SODIUM], disable: [SODIUM], verified: true } } });
  });
});

describe("崩溃排查状态：开始到结局", () => {
  it("任务 id 形如 bisect-<时间36进制>-<序号>；进度逐份替换，结束后记下这个实例的报告、清掉进行中的排查", async () => {
    await use();
    const done = startBisect(mockGameDir(), FABRIC);
    // 发出开始的同一刻就是进行中，后端还没推快照
    expect(state().active).toMatchObject({ versionId: FABRIC, snapshot: null, stopping: false });
    await done;

    const [call] = callsOf(ipc, "start_crash_bisect");
    expect(call.versionId).toBe(FABRIC);
    expect(String(call.taskId)).toMatch(/^bisect-[0-9a-z]+-\d+$/);
    // 复制进度、各轮开始与运行、判定后的快照都经过了状态
    const phases = history.flatMap((s) => (s.active === null || s.active.snapshot === null ? [] : [s.active.snapshot.phase]));
    expect([...new Set(phases)]).toEqual(["copying", "trial", "cleaning"]);
    // 每一轮的开始、运行与判定后各一份快照
    const rounds = history.flatMap((s) => (s.active !== null && s.active.snapshot !== null && s.active.snapshot.current !== null ? [[s.active.snapshot.current.index, s.active.snapshot.current.running]] : []));
    expect(rounds.slice(0, 2)).toEqual([
      [1, false],
      [1, true],
    ]);
    expect(state().active).toBeNull();
    const outcome = outcomeOf(FABRIC);
    if (outcome === undefined || outcome.kind !== "finished") throw new Error("应记下报告");
    expect(outcome.report.trials.map((t) => [t.index, t.kind, t.verdict])).toEqual([
      [1, "baseline", "reproduced"],
      [2, "no_mods", "passed"],
      [3, "search", "reproduced"],
      [4, "search", "reproduced"],
      [5, "verify", "passed"],
    ]);

    // 两次开始的任务 id 不重复；重新开始时先丢掉上一次的结局
    const again = startBisect(mockGameDir(), FABRIC);
    expect(outcomeOf(FABRIC)).toBeUndefined();
    await again;
    const ids = callsOf(ipc, "start_crash_bisect").map((c) => c.taskId);
    expect(new Set(ids).size).toBe(2);
  });

  it("命令失败记成这个实例的失败结局，不抛出：某一轮起不来、原版实例", async () => {
    await use();
    setMockBisectScript({
      conclusion: { kind: "not_reproduced" },
      trials: [{ kind: "baseline", verdict: "passed", enabled_count: 3, categories: [] }],
      failWith: { code: "java_not_found", message: "未找到可用的 Java" },
    });
    await startBisect(mockGameDir(), FABRIC);
    expect(state().active).toBeNull();
    expect(outcomeOf(FABRIC)).toEqual({ kind: "failed", error: { code: "java_not_found", message: "未找到可用的 Java" } });

    await startBisect(mockGameDir(), "1.21");
    expect(outcomeOf("1.21")).toEqual({
      kind: "failed",
      error: { code: "bisect_unsupported", message: "实例 1.21 无法排查崩溃：未安装加载器", detail: { id: "1.21", reason: "no_loader" } },
    });
    // 另一个实例的结局不受影响
    expect(outcomeOf(FABRIC)).toMatchObject({ kind: "failed", error: { code: "java_not_found" } });

    dismissBisectOutcome(mockGameDir(), FABRIC);
    expect(outcomeOf(FABRIC)).toBeUndefined();
    expect(outcomeOf("1.21")).toBeDefined();
  });

  it("还没查询过进行中的排查、或已有排查在进行时开始是调用方的缺陷：直接抛出，不调后端", async () => {
    await expect(startBisect(mockGameDir(), FABRIC)).rejects.toThrow("尚未查询进行中的崩溃排查");
    await use();
    setMockBisectHold(true);
    const first = startBisect(mockGameDir(), FABRIC);
    await expect(startBisect(mockGameDir(), "樱花生存")).rejects.toThrow(`实例 ${FABRIC} 正在排查崩溃`);
    expect(callsOf(ipc, "start_crash_bisect")).toHaveLength(1);
    setMockBisectHold(false);
    await first;
  });
});

describe("崩溃排查状态：停止", () => {
  it("收到第一份快照之前不能停；停止时标成停止中、按任务 id 取消，后端删掉副本后回到没有排查，不留结局", async () => {
    await use();
    setMockBisectHold(true);
    const done = startBisect(mockGameDir(), FABRIC);
    await expect(stopBisect()).rejects.toThrow("没有可停止的崩溃排查");
    await vi.waitFor(() => expect(state().active?.snapshot?.current?.running).toBe(true));
    const taskId = state().active?.taskId;

    await stopBisect();
    expect(state().active?.stopping).toBe(true);
    expect(callsOf(ipc, "cancel_task")).toEqual([{ taskId }]);

    await done;
    expect(state().active).toBeNull();
    expect(outcomeOf(FABRIC)).toBeUndefined();
    // 停止中推来的清理快照没有把停止中的标记冲掉
    const cleaning = history.flatMap((s) => (s.active !== null && s.active.snapshot !== null && s.active.snapshot.phase === "cleaning" ? [s.active.stopping] : []));
    expect(cleaning.length).toBeGreaterThan(0);
    expect(cleaning.every(Boolean)).toBe(true);
  });
});

describe("崩溃排查状态：按游戏目录区分", () => {
  /** mock 里另一个可切换过去的游戏目录；mock 的实例不分目录，切过去照样有同名的 FABRIC。 */
  const OTHER = "D:\\HMCL\\.minecraft";

  it("排查中途切换游戏目录：别的目录里的同名实例不算在排查，结论只记在排查时的目录下", async () => {
    await use();
    const here = mockGameDir();
    setMockBisectHold(true);
    const done = startBisect(here, FABRIC);
    await vi.waitFor(() => expect(state().active?.snapshot?.current?.running).toBe(true));
    await mockInvoke("set_game_directory", { path: OTHER });
    const active = state().active;
    if (active === null) throw new Error("应在排查");
    expect(isBisecting(active, here, FABRIC)).toBe(true);
    expect(isBisecting(active, OTHER, FABRIC)).toBe(false);

    setMockBisectHold(false);
    await done;
    expect(bisectOutcomeOf(state(), OTHER, FABRIC)).toBeUndefined();
    expect(bisectOutcomeOf(state(), here, FABRIC)).toMatchObject({ kind: "finished", report: { game_dir: here, version_id: FABRIC } });
    // 同一目录的另一种写法（大小写、末尾分隔符）照样认得
    expect(bisectOutcomeOf(state(), `${here.toUpperCase()}\\`, FABRIC)).toBeDefined();
  });

  it("实例被删除、改名或移走：给了目录只丢那个目录里的结局，没读到当前目录时各目录里同名的都丢", async () => {
    await use();
    const here = mockGameDir();
    await startBisect(here, FABRIC);
    await mockInvoke("set_game_directory", { path: OTHER });
    await startBisect(OTHER, FABRIC);
    expect(bisectOutcomeOf(state(), here, FABRIC)).toBeDefined();
    expect(bisectOutcomeOf(state(), OTHER, FABRIC)).toBeDefined();

    forgetBisectOutcome(OTHER, FABRIC);
    expect(bisectOutcomeOf(state(), OTHER, FABRIC)).toBeUndefined();
    expect(bisectOutcomeOf(state(), here, FABRIC)).toBeDefined();

    await startBisect(OTHER, FABRIC);
    forgetBisectOutcome(null, FABRIC);
    expect(bisectOutcomeOf(state(), here, FABRIC)).toBeUndefined();
    expect(bisectOutcomeOf(state(), OTHER, FABRIC)).toBeUndefined();
  });
});

describe("崩溃排查状态：不认得的枚举", () => {
  it("快照里的轮次种类、判定或线索类别不认得：收事件时直接抛错", async () => {
    await use();
    const snapshot = { task_id: "t", version_id: FABRIC, phase: "trial", copy: null, current: { index: 1, kind: "baseline", enabled_count: 3, suspects: 3, running: true }, trials: [] };
    expect(() => emit(CRASH_BISECT_EVENT, { state: "running", snapshot: { ...snapshot, current: { ...snapshot.current, kind: "guess" } } })).toThrow("崩溃排查的进度快照形状不对");
    expect(() => emit(CRASH_BISECT_EVENT, { state: "running", snapshot: { ...snapshot, phase: "warming" } })).toThrow("崩溃排查的进度快照形状不对");
    const trial = { index: 1, kind: "baseline", enabled_count: 3, verdict: "reproduced", duration_ms: 1, categories: ["mixin_failure"], session_log: null };
    expect(() => emit(CRASH_BISECT_EVENT, { state: "running", snapshot: { ...snapshot, trials: [{ ...trial, verdict: "maybe" }] } })).toThrow("崩溃排查的试跑记录形状不对");
    expect(() => emit(CRASH_BISECT_EVENT, { state: "running", snapshot: { ...snapshot, trials: [{ ...trial, categories: ["cosmic_ray"] }] } })).toThrow("崩溃排查的试跑记录形状不对");
    const report = { version_id: FABRIC, candidates: 3, conclusion: { kind: "found_maybe" }, trials: [], logs_dir: "D:/x" };
    expect(() => emit(CRASH_BISECT_EVENT, { state: "finished", task_id: "t", report })).toThrow("崩溃排查的报告形状不对");
    expect(() => emit(CRASH_BISECT_EVENT, { state: "paused", task_id: "t" })).toThrow("崩溃排查的事件形状不对");
    // 不认得的事件没有落进状态
    expect(state()).toEqual({ ready: true, active: null, outcomes: new Map() });
  });
});
