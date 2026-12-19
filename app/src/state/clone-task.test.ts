// @vitest-environment jsdom
// 复制实例的任务：入队参数与去重、步骤文案与进度、源实例的复制中活动与锁、完成后的落地与通知、失败或取消时排在副本名下的
// 任务随之取消，以及任务日志里种类的折叠与认回。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { taskPhaseText } from "../copy/flows";
import { locksOf } from "../domain/instance-locks";
import { TASK_JOURNAL_DEBOUNCE_MS } from "../domain/limits";
import type { InstallPhase } from "../domain/types";
import type { CloneOutcomeDto } from "../ipc/clone-upgrade";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import { CORE_EVENT, type TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, cancelledError, configDto, deferred, emit, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import type { LauncherStore } from "./store";
import type { Toast } from "./toasts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const SOURCE = "D:\\Games\\.minecraft";
const COPY = "生存 副本";
const PLAN: readonly InstallPhase[] = ["clone_copy", "clone_commit"];

function outcome(over: Partial<CloneOutcomeDto> = {}): CloneOutcomeDto {
  return { id: "生存", new_id: COPY, bytes: 96 * 1_048_576, files: 410, ...over };
}

let store: LauncherStore;
let instances: InstanceDto[];

async function boot(journal: TaskRecordDto[] = []): Promise<void> {
  resetRecorder(ipc);
  instances = [instanceDto("生存", { loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true }), instanceDto("创造")];
  bootOverrides(ipc, { instances, pins: ["生存"], journal, config: configDto({ game_dir: SOURCE }) });
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
}

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  await boot();
});

afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

function toastRows(): [Toast["tone"], string, string | undefined][] {
  return store.getState().toasts.map((t) => [t.tone, t.title, t.body]);
}

function instanceOf(id: string) {
  const inst = store.getState().instances.find((i) => i.id === id);
  if (inst === undefined) throw new Error(`实例 ${id} 不在列表里`);
  return inst;
}

/** 在副本上升级「生存」：先入队复制、再在副本名上入队升级。 */
async function upgradeOnCopy(): Promise<string> {
  return store.actions.upgradeInstance({ id: "生存", target: { mc_version: "1.21.4", loader: "fabric", loader_version: null }, migrations: [], disable: [], cloneAs: COPY, carryWorlds: null });
}

describe("入队与进行中", () => {
  it("命令参数为 taskId、gameDir、id 与 newName；任务挂在源实例上，详情写新名字；期间源实例记为复制中，除另一份复制外一切都锁住", async () => {
    const pending = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => pending.promise);
    const id = await store.actions.cloneInstance("生存", COPY);
    await settle();
    expect(callsOf(ipc, "clone_instance")).toEqual([{ taskId: `${id}#1`, gameDir: SOURCE, id: "生存", newName: COPY }]);
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ kind: "instance_clone", title: "复制「生存」", detail: `新实例「${COPY}」`, instanceId: "生存", status: "running" });
    const inst = instanceOf("生存");
    expect([inst.status, inst.activity]).toEqual(["ready", "cloning"]);
    expect(locksOf(inst, false)).toEqual({ mods: "cloning", rename: "cloning", repair: "cloning", delete: "cloning", launch: "cloning", move: "cloning", clone: null, upgrade: "cloning" });
    // 别的实例不受影响
    expect(instanceOf("创造").activity).toBeNull();
    expect(toastRows()).toEqual([["info", "已开始复制「生存」", "进度见下载任务"]]);
    pending.resolve(outcome());
    await settle();
  });

  it("步骤事件：进度按两步的权重折算，步骤文案写这一步", async () => {
    const pending = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => pending.promise);
    const id = await store.actions.cloneInstance("生存", COPY);
    await settle();
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "phase", plan: [...PLAN], index: 0 });
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "download", total: 410, finished: 205, bytes: 500, total_bytes: 1000, transferred: 500, speed: 100 });
    await settle();
    const copying = store.getState().tasks.find((t) => t.id === id);
    if (copying === undefined || copying.phase === null) throw new Error("任务没有步骤");
    expect(taskPhaseText(copying.phase, "short")).toBe("复制实例文件 · 第 1/2 步");
    // 权重 6 / 1：第一步走了一半
    expect(copying.progress).toBeCloseTo((6 * 0.5) / 7);
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "phase", plan: [...PLAN], index: 1 });
    await settle();
    const committing = store.getState().tasks.find((t) => t.id === id);
    if (committing === undefined || committing.phase === null) throw new Error("任务没有步骤");
    expect(taskPhaseText(committing.phase, "long")).toBe("第 2 步，共 2 步：创建新实例");
    expect(committing.progress).toBeCloseTo(6 / 7);
    pending.resolve(outcome());
    await settle();
  });

  it("同样的复制已在队列里时不重复入队，交回那个任务的 id；同一实例上的别的复制与补全排在后面，别的实例照常开工", async () => {
    ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    const first = await store.actions.cloneInstance("生存", COPY);
    expect(await store.actions.cloneInstance("生存", COPY)).toBe(first);
    expect(store.getState().toasts.at(-1)?.title).toBe("复制「生存」 已在下载队列中");
    await store.actions.cloneInstance("生存", "生存 二号");
    await store.actions.repairInstance("生存");
    await store.actions.repairInstance("创造");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.spec.args.newName, t.instanceId, t.status])).toEqual([
      ["clone_instance", COPY, "生存", "running"],
      ["clone_instance", "生存 二号", "生存", "queued"],
      ["repair_instance", undefined, "生存", "queued"],
      ["repair_instance", undefined, "创造", "running"],
    ]);
    expect(callsOf(ipc, "clone_instance").map((a) => a.newName)).toEqual([COPY]);
  });

  it("新名字不合规或与已有实例重名：不入队，原因写进错误", async () => {
    await expect(store.actions.cloneInstance("生存", "创造")).rejects.toThrow("已存在同名实例");
    await expect(store.actions.cloneInstance("生存", "a/b")).rejects.toThrow("名称中不能包含");
    expect(store.getState().tasks).toEqual([]);
    expect(callsOf(ipc, "clone_instance")).toEqual([]);
  });
});

describe("完成", () => {
  it("重扫实例与固定列表，新实例进入实例库；源实例不再是复制中；通知「已复制为」", async () => {
    ipc.overrides.set("clone_instance", () => {
      instances = [...instances, instanceDto(COPY, { loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true, created_at: T0 })];
      return outcome();
    });
    const scans = callsOf(ipc, "list_instances").length;
    const pinReads = callsOf(ipc, "get_sidebar_pins").length;
    const id = await store.actions.cloneInstance("生存", COPY);
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)?.status).toBe("done");
    expect(callsOf(ipc, "list_instances").length).toBeGreaterThan(scans);
    expect(callsOf(ipc, "get_sidebar_pins").length).toBeGreaterThan(pinReads);
    expect(store.getState().instances.map((i) => i.id).sort()).toEqual(["创造", "生存", COPY].sort());
    expect([instanceOf("生存").activity, instanceOf(COPY).activity]).toEqual([null, null]);
    expect(toastRows()).toEqual([
      ["info", "已开始复制「生存」", "进度见下载任务"],
      ["success", `已复制为「${COPY}」`, "新实例已加入实例库"],
    ]);
  });
});

describe("失败与取消", () => {
  it("在副本上升级：复制先跑、升级挂在副本名上等着；复制失败时升级与复制在同一次更新里取消，一次也不发给后端；同一实例上排着的别的任务照常开工", async () => {
    const pending = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => pending.promise);
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await upgradeOnCopy();
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.instanceId, t.status])).toEqual([
      ["clone_instance", "生存", "running"],
      ["upgrade_instance", COPY, "queued"],
      ["repair_instance", "生存", "queued"],
    ]);
    const frames: string[][] = [];
    store.subscribe(() => {
      const tasks = store.getState().tasks;
      if (tasks[0].status === "failed") frames.push(tasks.slice(1).map((t) => t.status));
    });
    pending.reject(new IpcError("io", "磁盘已满"));
    await settle();
    // 复制落为失败的那一次更新里升级已经是取消：调度没有机会先把它拉起来
    expect(frames[0]).toEqual(["cancelled", "queued"]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["clone_instance", "failed"],
      ["upgrade_instance", "cancelled"],
      ["repair_instance", "running"],
    ]);
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["生存"]);
    const failure = store.getState().toasts.find((t) => t.tone === "error");
    expect([failure?.title, failure?.body, failure?.action?.label]).toEqual(["复制「生存」失败", "磁盘已满", "重试"]);
  });

  it("复制被取消：排在副本名下的升级一并取消", async () => {
    const pending = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => pending.promise);
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await upgradeOnCopy();
    await settle();
    pending.reject(cancelledError());
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["clone_instance", "cancelled"],
      ["upgrade_instance", "cancelled"],
    ]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
    expect(store.getState().toasts.filter((t) => t.tone === "error")).toEqual([]);
  });

  it("复制还在排队时被取消：排在副本名下的升级同一次更新里取消，一次也不发给后端，只有一条取消通知", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    const upgrade = await upgradeOnCopy();
    await settle();
    const clone = store.getState().tasks.find((t) => t.spec.command === "clone_instance");
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["repair_instance", "running"],
      ["clone_instance", "queued"],
      ["upgrade_instance", "queued"],
    ]);
    await store.actions.cancelTask(clone?.id ?? "");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["repair_instance", "running"],
      ["clone_instance", "cancelled"],
      ["upgrade_instance", "cancelled"],
    ]);
    expect(store.getState().tasks.find((t) => t.id === upgrade)?.status).toBe("cancelled");
    expect(callsOf(ipc, "clone_instance")).toEqual([]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
    expect(toastRows().slice(-1)).toEqual([["info", "已取消：复制「生存」", undefined]]);
  });

  it("删除源实例时复制还在排队：复制随源实例取消，排在副本名下的升级一并取消，不发给后端", async () => {
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    ipc.overrides.set("cancel_task", () => {
      repair.reject(cancelledError());
      return true;
    });
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    ipc.overrides.set("delete_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return null;
    });
    await store.actions.repairInstance("生存");
    await upgradeOnCopy();
    await settle();
    await store.actions.deleteInstance("生存", 0);
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["repair_instance", "cancelled"],
      ["clone_instance", "cancelled"],
      ["upgrade_instance", "cancelled"],
    ]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
  });

  it("全部取消：排着的复制连带取消的升级不再单独取消一次，整批不报错", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    await upgradeOnCopy();
    await settle();
    await store.actions.cancelAllTasks();
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["repair_instance", "running"],
      ["clone_instance", "cancelled"],
      ["upgrade_instance", "cancelled"],
    ]);
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
  });

  it("复制成功：排在副本名下的升级随后在副本上开工，就地备份存档关着", async () => {
    const pending = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => pending.promise);
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    const upgrade = await upgradeOnCopy();
    await settle();
    instances = [...instances, instanceDto(COPY, { isolated: true })];
    pending.resolve(outcome());
    await settle();
    expect(callsOf(ipc, "upgrade_instance")).toEqual([
      {
        taskId: `${upgrade}#1`,
        gameDir: SOURCE,
        id: COPY,
        target: { mc_version: "1.21.4", loader: "fabric", loader_version: null },
        migrations: [],
        disable: [],
        backupWorlds: false,
      },
    ]);
  });

  it("被预检拦下：失败原因直接用后端写好的那句", async () => {
    const message = "无法复制实例「生存」：磁盘空间不足：需 4294967296 字节，剩 1073741824 字节";
    ipc.overrides.set("clone_instance", () => {
      throw new IpcError("instance_clone_blocked", message, { id: "生存", blocker: { kind: "insufficient_space", needed: 4294967296, available: 1073741824 } });
    });
    const id = await store.actions.cloneInstance("生存", COPY);
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "failed", error: { code: "instance_clone_blocked", message } });
    expect(store.getState().toasts.at(-1)?.body).toBe(message);
  });
});

describe("任务日志", () => {
  it("写回时种类折成 instance_move、命令照旧；重启后按命令认回 instance_clone，没跑完的记为中断，重试照原参数再复制", async () => {
    ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
    const id = await store.actions.cloneInstance("生存", COPY);
    await settle();
    await vi.advanceTimersByTimeAsync(TASK_JOURNAL_DEBOUNCE_MS);
    const saved = callsOf(ipc, "save_task_journal").at(-1)?.tasks as TaskRecordDto[];
    const record = saved.find((t) => t.id === id);
    expect(record).toMatchObject({ kind: "instance_move", title: "复制「生存」", status: "running", spec: { command: "clone_instance", args: { id: "生存", newName: COPY } } });

    store.stop();
    await boot(saved);
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ kind: "instance_clone", status: "failed", error: { code: "interrupted" } });
    ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
    store.actions.retryTask(id);
    await settle();
    expect(callsOf(ipc, "clone_instance")).toEqual([{ taskId: `${id}#2`, gameDir: SOURCE, id: "生存", newName: COPY }]);
  });

  it("复制命令记成别的种类是日志损坏：整份日志按读不出来报错", async () => {
    store.stop();
    const broken: TaskRecordDto = {
      id: "task-clone",
      kind: "instance_clone",
      title: "复制「生存」",
      detail: `新实例「${COPY}」`,
      instance_id: "生存",
      status: "failed",
      progress: 0.4,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: { code: "io", message: "磁盘已满" },
      created_at: T0 - 60_000,
      finished_at: T0 - 1000,
      spec: { command: "clone_instance", args: { id: "生存", newName: COPY } },
    };
    const errors = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await boot([broken]);
    expect(store.getState().status.tasks.kind).toBe("error");
    errors.mockRestore();
  });
});
