// @vitest-environment jsdom
// 移到另一个游戏目录的任务：入队参数、步骤文案、实例与基底的占用、完成后的落地与通知、失败原因、切换游戏目录之后的重试
// 与重启后的收尾。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { taskPhaseText } from "../copy/flows";
import { locksOf } from "../domain/instance-locks";
import { formatBytes } from "../domain/format";
import { TASK_JOURNAL_DEBOUNCE_MS } from "../domain/limits";
import type { InstallPhase } from "../domain/types";
import { APP_NAME } from "../lib/app-info";
import { IpcError } from "../ipc/errors";
import type { InstanceDto, MoveOutcomeDto } from "../ipc/instances";
import { CORE_EVENT, type TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { NetworkMonitor } from "./online";
import { LauncherStore } from "./store";
import type { Toast } from "./toasts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const GIB = 1024 ** 3;
const SOURCE = "D:\\Games\\.minecraft";
const TARGET = "E:\\HMCL\\.minecraft";
const CROSS: readonly InstallPhase[] = ["move_dependencies", "move_copy", "move_verify", "move_commit"];

function outcome(over: Partial<MoveOutcomeDto> = {}): MoveOutcomeDto {
  return { id: "生存", source: SOURCE, target: TARGET, target_name: "HMCL", registered: false, follow_ups: [], ...over };
}

let store: LauncherStore;
let instances: InstanceDto[];

/** network 给出时用它判断在线与否（断网恢复的通知要它），否则用全局的那个。 */
async function boot(journal: TaskRecordDto[] = [], network?: NetworkMonitor): Promise<void> {
  resetRecorder(ipc);
  instances = [instanceDto("生存", { loaders: [{ kind: "fabric", version: "0.16.10" }] }), instanceDto("创造")];
  bootOverrides(ipc, { instances, pins: ["生存"], journal, config: configDto({ game_dir: SOURCE }) });
  ipc.overrides.set("list_instances", () => instances);
  if (network === undefined) {
    store = await startedStore();
    return;
  }
  store = new LauncherStore({ network });
  store.start();
  await settle();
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

function lastToast(): Toast {
  const toast = store.getState().toasts.at(-1);
  if (toast === undefined) throw new Error("没有通知");
  return toast;
}

function toastOf(title: string): Toast {
  const toast = store.getState().toasts.find((t) => t.title === title);
  if (toast === undefined) throw new Error(`没有标题为「${title}」的通知`);
  return toast;
}

async function runAction(toast: Toast): Promise<void> {
  const action = toast.action;
  if (action === undefined || !("run" in action)) throw new Error(`通知「${toast.title}」没有命令类动作`);
  await action.run();
}

function moveRecord(id: string, status: TaskRecordDto["status"], error: TaskRecordDto["error"]): TaskRecordDto {
  return {
    id,
    kind: "instance_move",
    title: "移动「生存」",
    detail: `移至 HMCL · ${TARGET}`,
    instance_id: "生存",
    status,
    progress: 0.4,
    bytes: 0,
    total_bytes: null,
    speed_bps: 0,
    attempt: 1,
    error,
    created_at: T0 - 60_000,
    finished_at: status === "running" ? null : T0 - 1000,
    spec: { command: "move_instance", args: { id: "生存", source: SOURCE, target: TARGET } },
  };
}

describe("入队与进行中", () => {
  it("命令参数为 taskId、id、source 与 target；任务挂在实例上，详情写目标名与路径；期间实例记为移动中、一切都锁住", async () => {
    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([{ taskId: `${id}#1`, id: "生存", source: SOURCE, target: TARGET }]);
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ kind: "instance_move", title: "移动「生存」", detail: `移至 HMCL · ${TARGET}`, instanceId: "生存", status: "running" });
    const inst = store.getState().instances.find((i) => i.id === "生存");
    if (inst === undefined) throw new Error("实例不见了");
    expect([inst.status, inst.activity]).toEqual(["ready", "moving"]);
    expect(locksOf(inst, false)).toEqual({ mods: "moving", rename: "moving", repair: "moving", delete: "moving", launch: "moving", move: "moving", clone: "moving", upgrade: "moving" });
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["info", "已开始移动「生存」", "进度见下载任务"]]);
    pending.resolve(outcome());
    await settle();
  });

  it("步骤事件：第一步到达时重扫一次（基底此刻已被占住），进度按四步折算、只进不退，步骤文案写这一步", async () => {
    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    const scans = callsOf(ipc, "list_instances").length;
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "phase", plan: [...CROSS], index: 0 });
    await settle();
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "phase", plan: [...CROSS], index: 1 });
    emit(CORE_EVENT, { task_id: `${id}#1`, kind: "download", total: 100, finished: 50, bytes: 500, total_bytes: 1000, transferred: 500, speed: 100 });
    await settle();
    // 第二步之后不再重扫
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    const task = store.getState().tasks.find((t) => t.id === id);
    if (task === undefined || task.phase === null) throw new Error("任务没有步骤");
    expect(taskPhaseText(task.phase, "short")).toBe("复制实例与存档备份 · 第 2/4 步");
    // 权重 2 / 6 / 3 / 1：第二步走了一半
    expect(task.progress).toBeCloseTo((2 + 6 * 0.5) / 12);
    pending.resolve(outcome());
    await settle();
  });

  it("步骤文案：四个新键都有说法，跨盘与同盘两种步骤表都能解析", () => {
    expect(CROSS.map((_, index) => taskPhaseText({ plan: CROSS, index }, "long"))).toEqual([
      "第 1 步，共 4 步：补齐共用的游戏文件",
      "第 2 步，共 4 步：复制实例与存档备份",
      "第 3 步，共 4 步：校验复制出的文件",
      "第 4 步，共 4 步：移入目标游戏目录",
    ]);
    const same: readonly InstallPhase[] = ["move_dependencies", "move_commit"];
    expect(same.map((_, index) => taskPhaseText({ plan: same, index }, "short"))).toEqual(["补齐共用的游戏文件 · 第 1/2 步", "移入目标游戏目录 · 第 2/2 步"]);
  });

  it("移动与同一实例上的别的任务互斥：补全排在移动后面等着，别的实例不受影响", async () => {
    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    await store.actions.repairInstance("生存");
    await store.actions.repairInstance("创造");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.instanceId, t.status])).toEqual([
      ["move_instance", "生存", "running"],
      ["repair_instance", "生存", "queued"],
      ["repair_instance", "创造", "running"],
    ]);
    pending.resolve(outcome());
    await settle();
  });

  it("同一件事已在队列里时不重复入队，交回那个任务的 id", async () => {
    ipc.overrides.set("move_instance", () => new Promise(() => undefined));
    const first = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    expect(await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL")).toBe(first);
    expect(store.getState().tasks.filter((t) => t.kind === "instance_move")).toHaveLength(1);
    expect(lastToast().title).toBe("移动「生存」 已在下载队列中");
  });
});

describe("完成", () => {
  it("实例离开列表、侧栏固定随后端去掉；lastMove 与新列表同一次到达；通知「已移至「HMCL」」带「切换过去」", async () => {
    ipc.overrides.set("move_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return outcome();
    });
    ipc.overrides.set("get_sidebar_pins", () => []);
    const frames: string[][] = [];
    store.subscribe(() => {
      if (store.getState().lastMove !== null) frames.push(store.getState().instances.map((i) => i.id));
    });
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)?.status).toBe("done");
    expect(store.getState().instances.map((i) => i.id)).toEqual(["创造"]);
    expect(store.getState().sidebarPins).toEqual([]);
    expect(store.getState().lastMove).toEqual({ id: "生存", seq: 1 });
    // 外壳按 lastMove 把开着的实例页送去实例库：lastMove 第一次出现时，列表里已经没有它
    expect(frames[0]).toEqual(["创造"]);
    const toast = toastOf("已移至「HMCL」");
    expect([toast.tone, toast.body, toast.action?.label]).toEqual(["success", "「生存」已不在当前游戏目录中", "切换过去"]);
    // 全都跟过去了：没有补充提醒
    expect(store.getState().toasts.filter((t) => t.tone === "warning")).toEqual([]);

    ipc.overrides.set("set_game_directory", () => null);
    await runAction(toast);
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: TARGET }]);
  });

  /** 移动在跑时往同一实例排一个资源包安装与一个存档备份，它们排在移动后面等着。返回移动的结局由调用方给。 */
  async function queueBehindMove(): Promise<{ settleMove: (result: MoveOutcomeDto | Error) => void }> {
    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    ipc.overrides.set("install_resource", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    await store.actions.installResource({ resourceType: "resource_pack", platform: "modrinth", projectId: "faithful", name: "Faithful", targets: [{ instanceId: "生存", fileVersionId: "f1", world: null, optional: [] }] });
    await store.actions.backupWorld("生存", "w1", "樱花谷");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["move_instance", "running"],
      ["install_resource", "queued"],
      ["backup_world", "queued"],
    ]);
    return {
      settleMove: (result) => {
        if (result instanceof Error) pending.reject(result);
        else pending.resolve(result);
      },
    };
  }

  it("移动成功：排在它后面、挂在这个实例上的任务与完成同一次取消，一个也不发给后端；完成通知之后补一条列出它们", async () => {
    const { settleMove } = await queueBehindMove();
    const frames: string[][] = [];
    store.subscribe(() => {
      const move = store.getState().tasks[0];
      if (move.status === "done") frames.push(store.getState().tasks.slice(1).map((t) => t.status));
    });
    instances = instances.filter((i) => i.id !== "生存");
    settleMove(outcome());
    await settle();
    // 移动落为完成的那一次更新里，它们已经是取消：调度没有机会先把它们拉起来
    expect(frames[0]).toEqual(["cancelled", "cancelled"]);
    expect(callsOf(ipc, "install_resource")).toEqual([]);
    expect(callsOf(ipc, "backup_world")).toEqual([]);
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status, t.error])).toEqual([
      ["move_instance", "done", null],
      ["install_resource", "cancelled", null],
      ["backup_world", "cancelled", null],
    ]);
    const titles = store.getState().toasts.map((t) => t.title);
    expect(titles.indexOf("已取消 2 个排队中的任务")).toBeGreaterThan(titles.indexOf("已移至「HMCL」"));
    const dropped = toastOf("已取消 2 个排队中的任务");
    expect([dropped.tone, dropped.body, dropped.action?.label]).toEqual(["warning", "「生存」已不在当前游戏目录中，这些任务开始后也将失败。请切换过去后重新发起：安装 Faithful、备份「樱花谷」", "查看"]);
    expect(dropped.action !== undefined && "to" in dropped.action ? dropped.action.to : null).toEqual({ page: "tasks", filter: "failed" });
    // 取消不算失败：不进未读失败的计数，也没有下载失败的通知
    expect(store.getState().unseenFailures).toBe(0);
    expect(store.getState().toasts.filter((t) => t.tone === "error")).toEqual([]);
  });

  it("移动失败：实例还在原处，排着的任务照常开工，不取消也不补通知", async () => {
    const { settleMove } = await queueBehindMove();
    settleMove(new IpcError("instance_move_verify_failed", "副本与原件不一致", { path: "x.jar" }));
    await settle();
    expect(callsOf(ipc, "install_resource").map((a) => a.versionId)).toEqual(["生存"]);
    expect(callsOf(ipc, "backup_world").map((a) => a.id)).toEqual(["生存"]);
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([
      ["move_instance", "failed"],
      ["install_resource", "running"],
      ["backup_world", "running"],
    ]);
    expect(store.getState().toasts.some((t) => t.title.startsWith("已取消"))).toBe(false);
  });

  it("「切换过去」在还有任务进行时不切，原因经通知动作的错误处理报出", async () => {
    ipc.overrides.set("move_instance", (args) => (args.id === "生存" ? outcome() : new Promise(() => undefined)));
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    await store.actions.moveInstance("创造", SOURCE, TARGET, "HMCL");
    await settle();
    await expect(runAction(toastOf("已移至「HMCL」"))).rejects.toThrow("有游戏正在运行，或有任务正在使用当前游戏目录，结束后才能切换");
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
  });

  it("有几项没跟过去：完成通知之后补一条 warning，逐项写原因", async () => {
    ipc.overrides.set("move_instance", () =>
      outcome({
        follow_ups: [
          { kind: "play_records", reason: { kind: "failed", cause: { kind: "other", text: "记录文件被占用" } } },
          { kind: "cleanup", path: "D:\\Games\\.minecraft\\.petalfall\\moving\\a1", reason: { kind: "failed", cause: { kind: "other", text: "拒绝访问。 (os error 5)" } } },
        ],
      }),
    );
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    const warning = lastToast();
    expect([warning.tone, warning.title, warning.body]).toEqual([
      "warning",
      "「生存」已移动，有 2 项需要注意",
      "游玩记录未能随实例移动：记录文件被占用。原位置仍留有 D:\\Games\\.minecraft\\.petalfall\\moving\\a1，未能删除：拒绝访问。 (os error 5)",
    ]);
  });

  it("目标的依赖版本记录没改上：任务按完成落地，补一条 warning 点名这个实例、说切过去可能看不到它与下次打开时重试", async () => {
    ipc.overrides.set("move_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return outcome({ follow_ups: [{ kind: "base_record", reason: { kind: "failed", cause: { kind: "io", path: `${TARGET}\\.petalfall\\base-versions.json`, error: "拒绝访问。 (os error 5)" } } }] });
    });
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "done", error: null });
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([
      ["info", "已开始移动「生存」", "进度见下载任务"],
      ["success", "已移至「HMCL」", "「生存」已不在当前游戏目录中"],
      [
        "warning",
        "「生存」已移动，有 1 项需要注意",
        `未能从目标游戏目录的依赖版本记录中移除「生存」，切换过去后实例库中可能不显示该实例，下次打开${APP_NAME}时将重试：文件 IO 失败: ${TARGET}\\.petalfall\\base-versions.json：拒绝访问。 (os error 5)`,
      ],
    ]);
  });

  it("配置没存上：后端照成功返回、跟进项里多一项 config；任务按完成落地，补一条 warning 写清下次打开时补上", async () => {
    ipc.overrides.set("move_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return outcome({ follow_ups: [{ kind: "config", reason: { kind: "failed", cause: { kind: "other", text: "拒绝访问。 (os error 5)" } } }] });
    });
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "done", error: null });
    expect(store.getState().instances.map((i) => i.id)).toEqual(["创造"]);
    expect(store.getState().lastMove).toEqual({ id: "生存", seq: 1 });
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([
      ["info", "已开始移动「生存」", "进度见下载任务"],
      ["success", "已移至「HMCL」", "「生存」已不在当前游戏目录中"],
      ["warning", "「生存」已移动，有 1 项需要注意", `配置未能保存，下次打开${APP_NAME}时将重新保存：拒绝访问。 (os error 5)`],
    ]);
  });
});

describe("失败", () => {
  it("被拦下：拦截项随失败记录存下（也写进任务日志），原因按种类写；通知单独一条、带重试，不并进下载失败", async () => {
    ipc.overrides.set("move_instance", () => {
      throw new IpcError("instance_move_blocked", "实例 生存 不能移到 E:\\HMCL\\.minecraft：目标盘空间不够", {
        id: "生存",
        blocker: { kind: "insufficient_space", needed: 3 * GIB, available: GIB },
      });
    });
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    const reason = `目标磁盘空间不足：需要 ${formatBytes(3 * GIB)}，剩余 ${formatBytes(GIB)}`;
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "failed", error: { code: "instance_move_blocked", move_blocker: { kind: "insufficient_space", needed: 3 * GIB, available: GIB } } });
    expect([lastToast().tone, lastToast().title, lastToast().body, lastToast().action?.label]).toEqual(["error", "移动「生存」失败", reason, "重试"]);
    await vi.advanceTimersByTimeAsync(TASK_JOURNAL_DEBOUNCE_MS);
    const saved = callsOf(ipc, "save_task_journal").at(-1);
    expect((saved?.tasks as TaskRecordDto[]).find((t) => t.id === id)?.error).toMatchObject({ move_blocker: { kind: "insufficient_space", needed: 3 * GIB, available: GIB } });
  });

  it("复制出的文件对不上：说原件没动", async () => {
    ipc.overrides.set("move_instance", () => {
      throw new IpcError("instance_move_verify_failed", "副本与原件不一致：E:\\HMCL\\.minecraft\\.petalfall\\moving\\t\\instance\\x.jar", { path: "x.jar" });
    });
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(lastToast().body).toBe("复制出的文件与原件不一致，已放弃本次移动，原件未改动");
  });
});

describe("切换游戏目录之后", () => {
  const OTHER = "D:\\Other\\.minecraft";

  /** 一次失败的移动，随后切到另一个游戏目录；那边恰好也有一个叫「生存」的实例（列表照旧）。返回移动任务的 id。 */
  async function failedMoveThenSwitch(): Promise<string> {
    ipc.overrides.set("move_instance", () => {
      throw new IpcError("io", "目标盘拒绝访问");
    });
    const id = await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)?.status).toBe("failed");
    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: OTHER }));
    await store.actions.setGameDirectory(OTHER);
    await settle();
    expect(store.getState().settings?.gameDir).toBe(OTHER);
    return id;
  }

  it("单条重试在前端就拒绝并写明源目录，不发命令；切回去之后照发起时的源目录发出，切换与重试撞在一起时后端以 source_changed 兜底，原因写清切回去再移", async () => {
    const id = await failedMoveThenSwitch();
    expect(() => store.actions.retryTask(id)).toThrow(`此任务发起于游戏目录 ${SOURCE}，请切换回该目录后重试`);
    await settle();
    expect(callsOf(ipc, "move_instance")).toHaveLength(1);

    ipc.overrides.set("get_config", () => configDto({ game_dir: SOURCE }));
    await store.actions.setGameDirectory(SOURCE);
    await settle();
    ipc.overrides.set("move_instance", () => {
      throw new IpcError("instance_move_blocked", `实例 生存 不能移到 ${TARGET}：当前游戏目录已经换了，不是发起移动时的那个`, { id: "生存", blocker: { kind: "source_changed" } });
    });
    store.actions.retryTask(id);
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([
      { taskId: `${id}#1`, id: "生存", source: SOURCE, target: TARGET },
      { taskId: `${id}#2`, id: "生存", source: SOURCE, target: TARGET },
    ]);
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "failed", attempt: 2, error: { code: "instance_move_blocked", move_blocker: { kind: "source_changed" } } });
    expect([lastToast().tone, lastToast().title, lastToast().body, lastToast().action?.label]).toEqual(["error", "移动「生存」失败", "当前游戏目录已更换，请切换回发起移动时的游戏目录后重试", "重试"]);
  });

  it("「全部重试」与断网恢复的批量重试都不收移动：恢复通知只数别的失败，全部重试只把它们排回去", async () => {
    store.stop();
    let online = true;
    vi.spyOn(navigator, "onLine", "get").mockImplementation(() => online);
    await boot([], new NetworkMonitor(async () => online, { navigatorOnline: () => online, target: () => window }));
    const id = await failedMoveThenSwitch();
    ipc.overrides.set("install_java", () => {
      throw new IpcError("java_failed", "网络连接失败", { network: "connect" });
    });
    online = false;
    window.dispatchEvent(new Event("offline"));
    await store.actions.installJava(21);
    await settle();
    expect(store.getState().tasks.map((t) => [t.kind, t.status])).toEqual([
      ["instance_move", "failed"],
      ["java", "failed"],
    ]);

    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    online = true;
    window.dispatchEvent(new Event("online"));
    const toast = toastOf("网络已恢复");
    expect([toast.body, toast.action?.label]).toEqual(["有 1 个下载失败", "全部重试"]);
    await runAction(toast);
    await settle();
    expect(store.getState().tasks.map((t) => [t.kind, t.status, t.attempt])).toEqual([
      ["instance_move", "failed", 1],
      ["java", "running", 2],
    ]);
    expect(store.actions.retryFailedTasks()).toBe(0);
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([{ taskId: `${id}#1`, id: "生存", source: SOURCE, target: TARGET }]);
  });
});

describe("移动与失败任务的重试", () => {
  const MOVING = "实例正在移动到其他游戏目录";

  /** 往 instanceId 上备份存档 world 并让它失败，返回任务 id。 */
  async function failedBackup(instanceId: string, world: string): Promise<string> {
    ipc.overrides.set("backup_world", () => {
      throw new IpcError("io", "磁盘满了");
    });
    await store.actions.backupWorld(instanceId, world, world);
    await settle();
    const task = store.getState().tasks.at(-1);
    if (task === undefined || task.status !== "failed") throw new Error(`备份「${world}」没有失败`);
    return task.id;
  }

  it("移动成功：之前失败的与随之取消的都跟着实例记到目标目录、写进任务日志；源目录里的重试写明去哪里，切到目标目录照常重试、命令带目标目录", async () => {
    ipc.overrides.set("install_resource", () => {
      throw new IpcError("io", "磁盘满了");
    });
    await store.actions.installResource({ resourceType: "resource_pack", platform: "modrinth", projectId: "faithful", name: "Faithful", targets: [{ instanceId: "生存", fileVersionId: "f1", world: null, optional: [] }] });
    await settle();
    const failed = store.getState().tasks[0];
    expect([failed.spec.command, failed.status, failed.gameDir]).toEqual(["install_resource", "failed", SOURCE]);
    const failToast = toastOf("下载失败：安装 Faithful");
    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    await store.actions.backupWorld("生存", "w1", "樱花谷");
    await settle();
    const frames: (string | null)[][] = [];
    store.subscribe(() => {
      const tasks = store.getState().tasks;
      if (tasks[1].status === "done") frames.push(tasks.map((t) => t.gameDir));
    });
    instances = instances.filter((i) => i.id !== "生存");
    pending.resolve(outcome());
    await settle();
    // 移动落为完成的那一次更新里已经迁好：没有哪一帧让源目录里的重试按钮可点
    expect(frames[0]).toEqual([TARGET, SOURCE, TARGET]);
    // 移动本身发起于源目录，照旧
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status, t.gameDir])).toEqual([
      ["install_resource", "failed", TARGET],
      ["move_instance", "done", SOURCE],
      ["backup_world", "cancelled", TARGET],
    ]);
    await vi.advanceTimersByTimeAsync(TASK_JOURNAL_DEBOUNCE_MS);
    const saved = callsOf(ipc, "save_task_journal").at(-1)?.tasks as TaskRecordDto[];
    expect(saved.map((t) => [t.spec.command, t.game_dir])).toEqual([
      ["install_resource", TARGET],
      ["move_instance", SOURCE],
      ["backup_world", TARGET],
    ]);

    // 还在源目录：重试不再发出一个必报「本地未安装版本」的命令，单条、通知上的与全部重试都按目标目录挡下
    const elsewhere = `此任务发起于游戏目录 ${TARGET}，请切换回该目录后重试`;
    expect(() => store.actions.retryTask(failed.id)).toThrow(elsewhere);
    await expect(runAction(failToast)).rejects.toThrow(elsewhere);
    expect(store.actions.retryFailedTasks()).toBe(0);
    await settle();
    expect(callsOf(ipc, "install_resource")).toHaveLength(1);

    ipc.overrides.set("set_game_directory", () => null);
    ipc.overrides.set("get_config", () => configDto({ game_dir: TARGET }));
    instances = [instanceDto("生存")];
    await store.actions.setGameDirectory(TARGET);
    await settle();
    ipc.overrides.set("install_resource", () => new Promise(() => undefined));
    await runAction(failToast);
    await settle();
    expect(callsOf(ipc, "install_resource").map((a) => [a.versionId, a.taskId, a.gameDir])).toEqual([
      ["生存", `${failed.id}#1`, SOURCE],
      ["生存", `${failed.id}#2`, TARGET],
    ]);
    expect(store.getState().tasks.find((t) => t.id === failed.id)).toMatchObject({ status: "running", attempt: 2, gameDir: TARGET });
  });

  it("移动失败：实例还在原处，之前失败的任务照旧记着源目录、照常重试", async () => {
    const backup = await failedBackup("生存", "樱花谷");
    ipc.overrides.set("move_instance", () => {
      throw new IpcError("io", "目标盘拒绝访问");
    });
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status, t.gameDir])).toEqual([
      ["backup_world", "failed", SOURCE],
      ["move_instance", "failed", SOURCE],
    ]);
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    store.actions.retryTask(backup);
    await settle();
    expect(callsOf(ipc, "backup_world").at(-1)).toEqual({ id: "生存", world: "樱花谷", taskId: `${backup}#2`, gameDir: SOURCE });
  });

  it("移动期间：挂在这个实例上的失败，单条重试与通知上的重试带原因拒绝、不发命令；全部重试与断网恢复跳过它、不报错，别的实例与 Java 照常；移动失败后照常重试", async () => {
    store.stop();
    let online = true;
    vi.spyOn(navigator, "onLine", "get").mockImplementation(() => online);
    await boot([], new NetworkMonitor(async () => online, { navigatorOnline: () => online, target: () => window }));
    const mine = await failedBackup("生存", "樱花谷");
    const mineToast = toastOf("备份「樱花谷」失败");
    const other = await failedBackup("创造", "主城");
    ipc.overrides.set("install_java", () => {
      throw new IpcError("java_failed", "网络连接失败", { network: "connect" });
    });
    online = false;
    window.dispatchEvent(new Event("offline"));
    await store.actions.installJava(21);
    await settle();

    const pending = deferred<MoveOutcomeDto>();
    ipc.overrides.set("move_instance", () => pending.promise);
    await store.actions.moveInstance("生存", SOURCE, TARGET, "HMCL");
    await settle();
    expect(() => store.actions.retryTask(mine)).toThrow(MOVING);
    await expect(runAction(mineToast)).rejects.toThrow(MOVING);

    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    online = true;
    window.dispatchEvent(new Event("online"));
    const restored = toastOf("网络已恢复");
    expect([restored.body, restored.action?.label]).toEqual(["有 2 个下载失败", "全部重试"]);
    await runAction(restored);
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.instanceId, t.status, t.attempt])).toEqual([
      ["backup_world", "生存", "failed", 1],
      ["move_instance", "生存", "running", 1],
      ["backup_world", "创造", "running", 2],
      ["install_java", null, "running", 2],
    ]);
    expect(store.actions.retryFailedTasks()).toBe(0);
    await settle();
    expect(callsOf(ipc, "backup_world").map((a) => [a.id, a.taskId])).toEqual([
      ["生存", `${mine}#1`],
      ["创造", `${other}#1`],
      ["创造", `${other}#2`],
    ]);

    pending.reject(new IpcError("instance_move_verify_failed", "副本与原件不一致", { path: "x.jar" }));
    await settle();
    await runAction(mineToast);
    await settle();
    expect(callsOf(ipc, "backup_world").at(-1)).toEqual({ id: "生存", world: "樱花谷", taskId: `${mine}#2`, gameDir: SOURCE });
  });
});

describe("重启之后", () => {
  it("上次关闭时没完成的移动记为另一种中断：不能重试，「全部重试」与断网恢复的计数都跳过它；别的中断照常可重试", async () => {
    store.stop();
    const java: TaskRecordDto = {
      ...moveRecord("task-java", "running", null),
      kind: "java",
      title: "下载 Java 21",
      detail: "",
      instance_id: null,
      spec: { command: "install_java", args: { requiredMajor: 21 } },
    };
    await boot([moveRecord("task-move", "running", null), java]);
    const move = store.getState().tasks.find((t) => t.id === "task-move");
    expect(move).toMatchObject({ status: "failed", error: { code: "move_interrupted", message: `${APP_NAME}关闭时中断，重新打开时已自动收尾：实例已在目标游戏目录，或仍在原处` } });
    expect(store.getState().tasks.find((t) => t.id === "task-java")?.error?.code).toBe("interrupted");
    expect(() => store.actions.retryTask("task-move")).toThrow("已在打开时收尾，不能重试");
    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    expect(store.actions.retryFailedTasks()).toBe(1);
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([]);
    expect(store.getState().tasks.find((t) => t.id === "task-move")?.status).toBe("failed");
  });

  it("上次关闭时还在排队的移动没开过工：照普通中断记，可以重试，重试按原参数再移", async () => {
    store.stop();
    await boot([{ ...moveRecord("task-queued", "queued", null), finished_at: null }]);
    expect(store.getState().tasks[0]).toMatchObject({ status: "failed", error: { code: "interrupted" } });
    ipc.overrides.set("move_instance", () => new Promise(() => undefined));
    store.actions.retryTask("task-queued");
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([{ taskId: "task-queued#2", id: "生存", source: SOURCE, target: TARGET }]);
  });

  it("日志里被拦下的移动：拦截项逐项校验后读回；形状不对按日志损坏报错", async () => {
    store.stop();
    await boot([moveRecord("task-blocked", "failed", { code: "instance_move_blocked", message: "原文", move_blocker: { kind: "has_dependents", dependents: ["甲", "乙", "丙"] } })]);
    expect(store.getState().tasks[0].error).toEqual({ code: "instance_move_blocked", message: "原文", move_blocker: { kind: "has_dependents", dependents: ["甲", "乙", "丙"] } });

    store.stop();
    const broken = moveRecord("task-broken", "failed", { code: "instance_move_blocked", message: "原文", move_blocker: { kind: "has_dependents", dependents: "甲" } as never });
    const errors = vi.spyOn(console, "error").mockImplementation(() => undefined);
    await boot([broken]);
    expect(store.getState().status.tasks.kind).toBe("error");
    errors.mockRestore();
  });

  it("失败的移动跟着实例改名：命令参数与标题都换成新名字，重试按新名字移", async () => {
    store.stop();
    await boot([moveRecord("task-old", "failed", { code: "io", message: "磁盘满了" })]);
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
      return { id: "生存二" };
    });
    await store.actions.renameInstance("生存", "生存二");
    await settle();
    expect(store.getState().tasks[0]).toMatchObject({ title: "移动「生存二」", instanceId: "生存二", spec: { command: "move_instance", args: { id: "生存二", source: SOURCE, target: TARGET } } });
    ipc.overrides.set("move_instance", () => new Promise(() => undefined));
    store.actions.retryTask("task-old");
    await settle();
    expect(callsOf(ipc, "move_instance")).toEqual([{ taskId: "task-old#2", id: "生存二", source: SOURCE, target: TARGET }]);
  });
});
