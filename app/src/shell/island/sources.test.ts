import { describe, expect, it } from "vitest";
import { PHASE_LABEL, SESSION_COPY, STOPPED_LABEL, taskPhaseText } from "../../copy/flows";
import { TASK_STATUS_LABEL } from "../../copy/tasks";
import type { Task } from "../../domain/types";
import { KIND_ICON } from "../../domain/task-icons";
import { startSession, type SessionState } from "../../state/session";
import { newTask } from "../../state/tasks";
import { readActivities, type SourceInput } from "./sources";

const ACCOUNT = { uuid: "u-1", name: "Steve", kind: "offline" } as const;
const NAMES: Readonly<Record<string, string>> = { sakura: "樱花生存", atm10: "ATM10 天空版" };
const LABEL_SET = [PHASE_LABEL.preparing, PHASE_LABEL.downloading, PHASE_LABEL.launching, SESSION_COPY.stopping];

function session(instanceId: string, taskId: string, startedAt: number, patch: Partial<SessionState> = {}): SessionState {
  return { ...startSession(instanceId, taskId, ACCOUNT, startedAt, null), ...patch };
}

function task(id: string, patch: Partial<Task> = {}): Task {
  const base = newTask({ id, kind: "mod", title: `任务 ${id}`, detail: `详情 ${id}`, instanceId: "sakura", spec: { command: "install_resource", args: {} }, gameDir: null }, 1000);
  return { ...base, ...patch };
}

function input(patch: Partial<SourceInput>): SourceInput {
  return {
    sessions: [],
    tasks: [],
    // 调用方的约定：查不到实例时给实例 id
    instanceName: (id) => (id in NAMES ? NAMES[id] : id),
    stopping: new Set(),
    ...patch,
  };
}

describe("readActivities：会话", () => {
  it("加载阶段进 launches，按开始的先后，label 是阶段名，正在结束的换成「正在结束」", () => {
    const later = session("sakura", "s-2", 5000, { phase: "downloading", stageIndex: 4, progress: 0.4 });
    const earlier = session("ghost", "s-1", 2000, { phase: "launching", stageIndex: 6, progress: 0.85 });
    const result = readActivities(input({ sessions: [later, earlier], stopping: new Set(["s-1"]) }));
    expect(result.launches).toEqual([
      { sessionId: "s-1", instanceId: "ghost", title: "ghost", label: SESSION_COPY.stopping, labelSet: LABEL_SET, progress: 0.85 },
      { sessionId: "s-2", instanceId: "sakura", title: "樱花生存", label: PHASE_LABEL.downloading, labelSet: LABEL_SET, progress: 0.4 },
    ]);
    expect(result.games).toEqual([]);
    expect(result.ended).toEqual([]);
    expect(result.alerts).toEqual([]);
  });

  it("preparing 的 label 是「准备中」", () => {
    const result = readActivities(input({ sessions: [session("sakura", "s-1", 1000)] }));
    expect(result.launches).toEqual([{ sessionId: "s-1", instanceId: "sakura", title: "樱花生存", label: PHASE_LABEL.preparing, labelSet: LABEL_SET, progress: 0 }]);
  });

  it("运行中的进 games，按进入运行的先后，label 是运行中的说法，正在结束的换成「正在结束」", () => {
    const a = session("sakura", "s-1", 1000, { phase: "running", stageIndex: 8, progress: 1, runningSince: 9000 });
    const b = session("atm10", "s-2", 3000, { phase: "running", stageIndex: 8, progress: 1, runningSince: 4000 });
    const result = readActivities(input({ sessions: [a, b], stopping: new Set(["s-1"]) }));
    expect(result.games).toEqual([
      { sessionId: "s-2", instanceId: "atm10", title: "ATM10 天空版", label: SESSION_COPY.runningLabel, since: 4000 },
      { sessionId: "s-1", instanceId: "sakura", title: "樱花生存", label: SESSION_COPY.stopping, since: 9000 },
    ]);
    expect(result.launches).toEqual([]);
  });

  it("运行中却没有进入运行的时刻是状态坏了，抛错", () => {
    const broken = session("sakura", "s-1", 1000, { phase: "running" });
    expect(() => readActivities(input({ sessions: [broken] }))).toThrow("运行中的会话 s-1 没有进入运行的时刻");
  });

  it("stopped 的进 ended：玩过的给出本局时长，取消的启动时长为 null，按结束的先后", () => {
    const played = session("sakura", "s-1", 1000, { phase: "stopped", stopReason: "exited", runningSince: 2000, phaseSince: 65_000 });
    const killed = session("atm10", "s-2", 1500, { phase: "stopped", stopReason: "killed", runningSince: 3000, phaseSince: 33_000 });
    const cancelled = session("ghost", "s-3", 4000, { phase: "stopped", stopReason: "cancelled", phaseSince: 70_000 });
    // 玩家点过结束、随后停下的会话不再说「正在结束」
    const result = readActivities(input({ sessions: [played, killed, cancelled], stopping: new Set(["s-1"]) }));
    expect(result.ended).toEqual([
      { sessionId: "s-2", instanceId: "atm10", title: "ATM10 天空版", label: STOPPED_LABEL.killed, elapsedMs: 30_000 },
      { sessionId: "s-1", instanceId: "sakura", title: "樱花生存", label: STOPPED_LABEL.exited, elapsedMs: 63_000 },
      { sessionId: "s-3", instanceId: "ghost", title: "ghost", label: STOPPED_LABEL.cancelled, elapsedMs: null },
    ]);
  });

  it("stopped 却没有结束原因时抛错", () => {
    const broken = session("sakura", "s-1", 1000, { phase: "stopped" });
    expect(() => readActivities(input({ sessions: [broken] }))).toThrow("已结束的会话 s-1 没有结束原因");
  });

  it("failed 与 crashed 进 alerts，label 分别是启动失败与已崩溃，按出事的先后", () => {
    const crashed = session("sakura", "s-1", 1000, { phase: "crashed", runningSince: 2000, phaseSince: 50_000, crash: { status: "pending" } });
    const failed = session("atm10", "s-2", 3000, { phase: "failed", phaseSince: 4000, failure: { code: "java_missing", params: {} } });
    const result = readActivities(input({ sessions: [crashed, failed] }));
    expect(result.alerts).toEqual([
      { sessionId: "s-2", instanceId: "atm10", title: "ATM10 天空版", label: PHASE_LABEL.failed },
      { sessionId: "s-1", instanceId: "sakura", title: "樱花生存", label: PHASE_LABEL.crashed },
    ]);
    expect(result.ended).toEqual([]);
  });
});

describe("readActivities：任务", () => {
  it("只有 running 的进 tasks，按开始的先后；标题、图标、阶段说法与快览一致，进度与速度取任务自己的", () => {
    const phased = task("t-2", {
      kind: "modpack",
      title: "导入 ATM10",
      instanceId: null,
      status: "running",
      startedAt: 8000,
      progress: 0.42,
      speedBps: 2_500_000,
      phase: { plan: ["modpack_read", "downloads", "modpack_overrides"], index: 1, batch: null, fraction: 0 },
    });
    const plain = task("t-1", { kind: "java", title: "Java 21", detail: "下载运行时", instanceId: null, status: "running", startedAt: 3000, progress: 0.1, speedBps: 0 });
    const paused = task("t-3", { status: "paused", startedAt: 1000, pausedAt: 6000 });
    const result = readActivities(input({ tasks: [phased, plain, paused] }));
    expect(result.tasks).toEqual([
      { taskId: "t-1", title: "Java 21", icon: KIND_ICON.java, label: "下载运行时", doneLabel: TASK_STATUS_LABEL.done, progress: 0.1, speed: 0 },
      {
        taskId: "t-2",
        title: "导入 ATM10",
        icon: KIND_ICON.modpack,
        label: taskPhaseText({ plan: ["modpack_read", "downloads", "modpack_overrides"], index: 1 }, "short"),
        doneLabel: TASK_STATUS_LABEL.done,
        progress: 0.42,
        speed: 2_500_000,
      },
    ]);
  });

  it("几个实例装同一个版本时标题前带实例名，标题里已写着实例名的不重复带", () => {
    const install = (id: string, instanceId: string, startedAt: number) =>
      task(id, { kind: "game", title: "安装 1.21.1", instanceId, status: "running", startedAt, spec: { command: "install_version", args: {} } });
    const move = task("t-3", { kind: "instance_move", title: "移动「生存」", instanceId: "生存", status: "running", startedAt: 3000, spec: { command: "move_instance", args: {} } });
    expect(readActivities(input({ tasks: [install("t-1", "建筑创造", 1000), install("t-2", "红石试验", 2000), move] })).tasks.map((t) => t.title)).toEqual([
      "建筑创造 · 安装 1.21.1",
      "红石试验 · 安装 1.21.1",
      "移动「生存」",
    ]);
  });

  it("运行时不下载的任务（备份、移动实例）速度为 null，下载类照给", () => {
    const backup = task("t-1", { kind: "world_backup", status: "running", startedAt: 1000, speedBps: 40_000_000 });
    const move = task("t-2", { kind: "instance_move", status: "running", startedAt: 2000, speedBps: 90_000_000 });
    const upgrade = task("t-3", { kind: "instance_upgrade", status: "running", startedAt: 3000, speedBps: 1_200_000 });
    expect(readActivities(input({ tasks: [backup, move, upgrade] })).tasks.map((t) => [t.taskId, t.speed])).toEqual([
      ["t-1", null],
      ["t-2", null],
      ["t-3", 1_200_000],
    ]);
  });

  it("原版实例装加载器的升级任务用加载器的图标", () => {
    const upgrade = task("t-1", { kind: "instance_upgrade", status: "running", startedAt: 1000, spec: { command: "upgrade_instance", args: { addLoader: true } } });
    expect(readActivities(input({ tasks: [upgrade] })).tasks.map((t) => t.icon)).toEqual([KIND_ICON.loader]);
  });

  it("排队的只计数，完成的 id 进 finished，失败与取消的都不算", () => {
    const tasks = [
      task("q-1"),
      task("q-2"),
      task("d-1", { status: "done", progress: 1, finishedAt: 5000 }),
      task("d-2", { status: "done", progress: 1, finishedAt: 6000 }),
      task("f-1", { status: "failed", finishedAt: 7000 }),
      task("c-1", { status: "cancelled", finishedAt: 8000 }),
      task("p-1", { status: "paused", startedAt: 1000, pausedAt: 2000 }),
    ];
    const result = readActivities(input({ tasks }));
    expect(result.tasks).toEqual([]);
    expect(result.queued).toBe(2);
    expect([...result.finished]).toEqual(["d-1", "d-2"]);
  });

  it("运行中却没有开始时刻是状态坏了，抛错", () => {
    expect(() => readActivities(input({ tasks: [task("t-1", { status: "running" })] }))).toThrow("进行中的任务 t-1 没有开始时刻");
  });

  it("没有会话与任务时各项为空", () => {
    const result = readActivities(input({}));
    expect(result).toEqual({ launches: [], games: [], ended: [], alerts: [], tasks: [], queued: 0, finished: new Set() });
  });
});
