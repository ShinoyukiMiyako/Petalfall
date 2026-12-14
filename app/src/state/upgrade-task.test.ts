// @vitest-environment jsdom
// 升级游戏版本的任务：就地升级与在副本上升级的入队参数、复制与升级的先后、复制没做成时排着的升级、完成与失败后的重读与通知，
// 以及任务日志里种类的折叠与认回。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { locksOf } from "../domain/instance-locks";
import { TASK_JOURNAL_DEBOUNCE_MS } from "../domain/limits";
import type { CloneOutcomeDto, UpgradeOutcomeDto, UpgradeTargetArg } from "../ipc/clone-upgrade";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, cancelledError, configDto, deferred, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { resources } from "./resource";
import type { LauncherStore, UpgradePlan } from "./store";
import { shownKind } from "./tasks";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const GAME_DIR = "D:/Games/.minecraft";
const TARGET: UpgradeTargetArg = { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10" };
const MIGRATIONS = [{ file_name: "sodium-0.5.3.jar", mod_version_id: "sodium-121" }];
const DISABLE = ["old-lib.jar"];
const COPY = "生存 副本";

function plan(cloneAs: string | null): UpgradePlan {
  return { id: "生存", target: TARGET, migrations: MIGRATIONS, disable: DISABLE, cloneAs, carryWorlds: null };
}

function upgraded(id: string, over: Partial<UpgradeOutcomeDto> = {}): UpgradeOutcomeDto {
  return {
    id,
    from: { mc_version: "1.20.1", loader: "fabric", loader_version: "0.15.11", optifine: null },
    to: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
    backed_up: [],
    migrated: ["sodium-0.6.5.jar"],
    disabled: ["old-lib.jar.disabled"],
    failed: [],
    ...over,
  };
}

const fabricOn = (mc: string, version: string): Partial<InstanceDto> => ({ mc_version: mc, loaders: [{ kind: "fabric", version }], isolated: true });

let store: LauncherStore;
let instances: InstanceDto[];

async function boot(journal: TaskRecordDto[] = []): Promise<void> {
  resetRecorder(ipc);
  instances = [instanceDto("生存", fabricOn("1.20.1", "0.15.11")), instanceDto("创造")];
  bootOverrides(ipc, { instances, journal, config: configDto({ game_dir: GAME_DIR }) });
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

function tasksView(): [string, string | null, string][] {
  return store.getState().tasks.map((t) => [t.spec.command, t.instanceId, t.status]);
}

/** 往缓存里放一份数据并确认它被缓存住（第二次读不再请求）。 */
async function cached(key: string): Promise<ReturnType<typeof vi.fn>> {
  const fetcher = vi.fn(() => Promise.resolve(key));
  await resources.read(key, fetcher);
  await resources.read(key, fetcher);
  expect(fetcher).toHaveBeenCalledTimes(1);
  return fetcher;
}

async function readCount(key: string, fetcher: ReturnType<typeof vi.fn>): Promise<number> {
  await resources.read(key, fetcher as () => Promise<string>);
  return fetcher.mock.calls.length;
}

describe("入队", () => {
  it("就地升级：只入队一个升级任务，参数带目标、选择与 backupWorlds: true；期间实例算安装中", async () => {
    const pending = deferred<UpgradeOutcomeDto>();
    ipc.overrides.set("upgrade_instance", () => pending.promise);
    const id = await store.actions.upgradeInstance(plan(null));
    await settle();
    expect(callsOf(ipc, "upgrade_instance")).toEqual([{ taskId: `${id}#1`, gameDir: GAME_DIR, id: "生存", target: TARGET, migrations: MIGRATIONS, disable: DISABLE, backupWorlds: true }]);
    expect(callsOf(ipc, "clone_instance")).toEqual([]);
    expect(store.getState().tasks.map((t) => [t.id, t.kind, t.title, t.detail, t.instanceId, t.status])).toEqual([
      [id, "instance_upgrade", "升级「生存」", "升至 1.21.1 · Fabric 0.16.10", "生存", "running"],
    ]);
    const inst = store.getState().instances.find((i) => i.id === "生存");
    if (inst === undefined) throw new Error("实例不见了");
    expect(inst.status).toBe("installing");
    expect([locksOf(inst, false).mods, locksOf(inst, false).clone, locksOf(inst, false).upgrade]).toEqual(["installing", "installing", "installing"]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["info", "已开始升级「生存」", "进度见下载任务"]]);
    pending.resolve(upgraded("生存"));
    await settle();
  });

  it("Fabric 没给加载器版本时详情只写加载器名；同样的升级已在队里时交回那个任务", async () => {
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    const target = { ...TARGET, loader_version: null };
    const id = await store.actions.upgradeInstance({ ...plan(null), target });
    expect(store.getState().tasks.find((t) => t.id === id)?.detail).toBe("升至 1.21.1 · Fabric");
    expect(await store.actions.upgradeInstance({ ...plan(null), target })).toBe(id);
    expect(store.getState().tasks.filter((t) => t.kind === "instance_upgrade")).toHaveLength(1);
  });

  it("在副本上升级：先入队复制、再在副本名上入队升级（backupWorlds: false），升级等复制做完才开工", async () => {
    const clone = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => clone.promise);
    const upgrade = deferred<UpgradeOutcomeDto>();
    ipc.overrides.set("upgrade_instance", () => upgrade.promise);
    const id = await store.actions.upgradeInstance(plan(COPY));
    await settle();
    expect(tasksView()).toEqual([
      ["clone_instance", "生存", "running"],
      ["upgrade_instance", COPY, "queued"],
    ]);
    expect(store.getState().tasks[1].id).toBe(id);
    expect(callsOf(ipc, "clone_instance")).toEqual([{ taskId: `${store.getState().tasks[0].id}#1`, gameDir: GAME_DIR, id: "生存", newName: COPY }]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
    // 原实例在复制期间只是被读：记为复制中，不算安装中
    expect(store.getState().instances.find((i) => i.id === "生存")?.activity).toBe("cloning");

    instances = [...instances, instanceDto(COPY, fabricOn("1.20.1", "0.15.11"))];
    clone.resolve({ id: "生存", new_id: COPY, bytes: 96, files: 4 });
    await settle();
    expect(callsOf(ipc, "upgrade_instance")).toEqual([{ taskId: `${id}#1`, gameDir: GAME_DIR, id: COPY, target: TARGET, migrations: MIGRATIONS, disable: DISABLE, backupWorlds: false }]);
    expect(tasksView()).toEqual([
      ["clone_instance", "生存", "done"],
      ["upgrade_instance", COPY, "running"],
    ]);
    expect(store.getState().toasts.map((t) => t.title)).toEqual(["已开始升级「生存 副本」", "已复制为「生存 副本」"]);
    upgrade.resolve(upgraded(COPY));
    await settle();
  });

  it.each([
    ["失败", new IpcError("io", "磁盘已满"), "failed"],
    ["取消", cancelledError(), "cancelled"],
  ])("复制%s：排在副本名下的升级随之取消，一次也不发给后端", async (_, error, status) => {
    const clone = deferred<CloneOutcomeDto>();
    ipc.overrides.set("clone_instance", () => clone.promise);
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await store.actions.upgradeInstance(plan(COPY));
    await settle();
    clone.reject(error);
    await settle();
    expect(tasksView()).toEqual([
      ["clone_instance", "生存", status],
      ["upgrade_instance", COPY, "cancelled"],
    ]);
    expect(callsOf(ipc, "upgrade_instance")).toEqual([]);
  });
});

describe("落地", () => {
  const KEYS = [
    "mods:生存",
    "history:生存",
    "mod-updates:生存",
    "content:生存",
    // 资源包与光影的可更新项按游戏版本挑
    "pack-updates:生存",
    // 升级可能把实例的隔离设为开启
    "settings:生存",
    "upgrade-record:生存",
    "upgrade-preview:生存:1.21.1|fabric|0.16.10",
    // 开工前写的存档备份要在备份列表里看得到
    "world-backups:生存:新的世界",
  ];

  it("升级成功：重扫实例，这个实例的 Mod、历史、更新、内容、存档备份、升级记录与预检都失效，别的实例的 Mod 不动；通知写目标版本与 Mod 的变动", async () => {
    const fetchers = await Promise.all(KEYS.map(cached));
    const other = await cached("mods:创造");
    ipc.overrides.set("upgrade_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, ...fabricOn("1.21.1", "0.16.10") } : i));
      return upgraded("生存", { migrated: ["a.jar", "b.jar"], disabled: ["c.jar.disabled", "d.jar.disabled"], failed: [{ file_name: "d.jar", reason: "平台上未找到该版本" }] });
    });
    const scans = callsOf(ipc, "list_instances").length;
    const id = await store.actions.upgradeInstance(plan(null));
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)?.status).toBe("done");
    expect(callsOf(ipc, "list_instances").length).toBeGreaterThan(scans);
    expect(store.getState().instances.find((i) => i.id === "生存")).toMatchObject({ status: "ready", mcVersion: "1.21.1" });
    for (const [index, key] of KEYS.entries()) expect(await readCount(key, fetchers[index])).toBe(2);
    expect(await readCount("mods:创造", other)).toBe(1);
    const toast = store.getState().toasts.at(-1);
    expect([toast?.tone, toast?.title, toast?.body]).toEqual(["success", "「生存」已升级到 1.21.1 · Fabric 0.16.10", "已更新 2 个 Mod，已停用 2 个，1 个更新失败"]);
  });

  it("升级失败：后端已按记录退回，这个实例的同一批数据照样失效；失败通知带后端原因", async () => {
    const fetchers = await Promise.all(KEYS.map(cached));
    ipc.overrides.set("upgrade_instance", () => Promise.reject(new IpcError("install_failed", "installer jar 内缺少条目: 版本清单中的 1.21.1")));
    await store.actions.upgradeInstance(plan(null));
    await settle();
    expect(tasksView()).toEqual([["upgrade_instance", "生存", "failed"]]);
    for (const [index, key] of KEYS.entries()) expect(await readCount(key, fetchers[index])).toBe(2);
    const toast = store.getState().toasts.at(-1);
    expect([toast?.tone, toast?.title, toast?.body]).toEqual(["error", "升级「生存」失败", "installer jar 内缺少条目: 版本清单中的 1.21.1"]);
  });
});

describe("原版实例装加载器", () => {
  const FABRIC_SAME: UpgradeTargetArg = { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10" };

  async function bootVanilla(): Promise<void> {
    store.stop();
    resetRecorder(ipc);
    instances = [instanceDto("原版", { mc_version: "1.21.1", loaders: [], isolated: false })];
    bootOverrides(ipc, { instances, config: configDto({ game_dir: GAME_DIR }) });
    ipc.overrides.set("list_instances", () => instances);
    store = await startedStore();
  }

  it("带着存档转隔离：参数带 carryWorlds、backupWorlds 为 false；开工通知说装的是哪个加载器", async () => {
    await bootVanilla();
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    await store.actions.upgradeInstance({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], cloneAs: null, carryWorlds: ["家"] });
    await settle();
    expect(callsOf(ipc, "upgrade_instance")).toEqual([
      expect.objectContaining({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], backupWorlds: false, carryWorlds: ["家"] }),
    ]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["info", "已开始为「原版」安装 Fabric", "进度见下载任务"]]);
  });

  it("装好后通知写装上的加载器与版本，带去发现页给它装 Mod 的入口", async () => {
    await bootVanilla();
    ipc.overrides.set("upgrade_instance", () => {
      instances = [instanceDto("原版", { mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.10" }], isolated: true })];
      return upgraded("原版", { from: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, to: { ...FABRIC_SAME, optifine: null }, migrated: [], disabled: [] });
    });
    await store.actions.upgradeInstance({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], cloneAs: null, carryWorlds: [] });
    await settle();
    const toast = store.getState().toasts.at(-1);
    expect([toast?.tone, toast?.title, toast?.body]).toEqual(["success", "「原版」已安装 Fabric 0.16.10", undefined]);
    expect(toast?.action).toMatchObject({ label: "去发现", to: { page: "discover", kind: "mod", forInstance: "原版" } });
  });

  it("任务行与失败通知按安装加载器写，与开始通知一致；类别归在加载器", async () => {
    await bootVanilla();
    ipc.overrides.set("upgrade_instance", () => Promise.reject(new IpcError("install_failed", "安装器退出")));
    const id = await store.actions.upgradeInstance({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], cloneAs: null, carryWorlds: [] });
    await settle();
    const task = store.getState().tasks.find((t) => t.id === id);
    if (task === undefined) throw new Error("没有安装加载器的任务");
    expect([task.kind, task.title, task.detail, task.status, shownKind(task)]).toEqual(["instance_upgrade", "为「原版」安装 Fabric", "1.21.1 · Fabric 0.16.10", "failed", "loader"]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([
      ["info", "已开始为「原版」安装 Fabric", "进度见下载任务"],
      ["error", "为「原版」安装 Fabric 失败", "安装器退出"],
    ]);
  });

  it("在副本上装：先入队复制，副本上的任务与开工通知照样按安装加载器写，参数带 addLoader", async () => {
    await bootVanilla();
    ipc.overrides.set("clone_instance", () => new Promise(() => undefined));
    const id = await store.actions.upgradeInstance({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], cloneAs: "原版 副本", carryWorlds: ["家"] });
    await settle();
    const task = store.getState().tasks.find((t) => t.id === id);
    if (task === undefined) throw new Error("没有安装加载器的任务");
    expect([task.instanceId, task.title, task.detail, shownKind(task)]).toEqual(["原版 副本", "为「原版 副本」安装 Fabric", "1.21.1 · Fabric 0.16.10", "loader"]);
    expect(task.spec.args).toEqual({ id: "原版 副本", target: FABRIC_SAME, migrations: [], disable: [], backupWorlds: false, carryWorlds: ["家"], addLoader: true });
    expect(tasksView()[0]).toEqual(["clone_instance", "原版", "running"]);
    expect(store.getState().toasts.map((t) => t.title)).toEqual(["已开始为「原版 副本」安装 Fabric"]);
  });

  it("失败后实例改名：标题照安装加载器写成新名字，不变回升级", async () => {
    await bootVanilla();
    ipc.overrides.set("upgrade_instance", () => Promise.reject(new IpcError("install_failed", "安装器退出")));
    const id = await store.actions.upgradeInstance({ id: "原版", target: FABRIC_SAME, migrations: [], disable: [], cloneAs: null, carryWorlds: [] });
    await settle();
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "原版" ? { ...i, id: "原版二" } : i));
      return { id: "原版二" };
    });
    await store.actions.renameInstance("原版", "原版二");
    const task = store.getState().tasks.find((t) => t.id === id);
    expect([task?.instanceId, task?.title]).toEqual(["原版二", "为「原版二」安装 Fabric"]);
  });
});

describe("任务日志", () => {
  it("升级写进日志时折成 repair，读回时按命令认回 instance_upgrade", async () => {
    ipc.overrides.set("upgrade_instance", () => new Promise(() => undefined));
    const id = await store.actions.upgradeInstance(plan(null));
    await vi.advanceTimersByTimeAsync(TASK_JOURNAL_DEBOUNCE_MS * 2);
    const saved = callsOf(ipc, "save_task_journal").at(-1);
    if (saved === undefined) throw new Error("任务日志没有写回");
    const record = (saved.tasks as TaskRecordDto[]).find((t) => t.id === id);
    if (record === undefined) throw new Error("日志里没有升级任务");
    expect([record.kind, record.spec.command, record.title, record.instance_id]).toEqual(["repair", "upgrade_instance", "升级「生存」", "生存"]);

    store.stop();
    await boot([{ ...record, status: "failed", finished_at: T0, error: { code: "io", message: "磁盘已满" } }]);
    expect(store.getState().tasks.map((t) => [t.id, t.kind, t.status])).toEqual([[id, "instance_upgrade", "failed"]]);
  });
});
