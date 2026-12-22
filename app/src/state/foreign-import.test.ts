// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { INSTANCE_NAME_ERROR, RETRY_REPEATS_REASON, TASK_TOAST } from "../copy/flows";
import type { Task } from "../domain/types";
import { IpcError } from "../ipc/errors";
import type { ForeignImportOutcomeDto, ForeignInstanceRef } from "../ipc/foreign";
import type { InstanceDto } from "../ipc/instances";
import type { TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { resources } from "./resource";
import type { ImportForeignSpec, LauncherStore } from "./store";
import { findDuplicate, isPhasedTask, newTask, retryBlockedReason, tasksToStart } from "./tasks";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const GAME_DIR = "D:/Games/.minecraft";
const SOURCE: ForeignInstanceRef = { kind: "folder", launcher: "prism", dir: "C:\\Users\\player\\AppData\\Roaming\\PrismLauncher\\instances\\樱花生存" };
const NAME = "樱花生存";
const SPEC: ImportForeignSpec = { source: SOURCE, name: NAME, cover: "grass", launcherName: "Prism Launcher", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.9" };

function importTask(id: string, name: string, overrides: Partial<Task> = {}): Task {
  return {
    ...newTask({ gameDir: GAME_DIR, id, kind: "modpack", title: `从 Prism Launcher 导入 ${name}`, detail: "", instanceId: name, spec: { command: "import_foreign_instance", args: { source: SOURCE, name } } }, T0),
    ...overrides,
  };
}

describe("从其他启动器导入：任务表的纯函数", () => {
  it("去重按新实例名、不分大小写：来源不同也算同一件事，名字不同不算", () => {
    const tasks = [importTask("t1", "Fabric")];
    const other: ForeignInstanceRef = { kind: "modrinth_app", data_dir: "C:\\Users\\player\\AppData\\Roaming\\ModrinthApp", profile: "fabric" };
    expect(findDuplicate(tasks, { command: "import_foreign_instance", args: { source: other, name: "fabric" } })?.id).toBe("t1");
    expect(findDuplicate(tasks, { command: "import_foreign_instance", args: { source: SOURCE, name: "Fabric 2" } })).toBeUndefined();
  });

  it("写整个实例目录：同一实例（不分大小写）上的别的任务等它做完；开工前就按分步任务显示", () => {
    const mods = newTask({ gameDir: GAME_DIR, id: "m1", kind: "mod", title: "Sodium", detail: "", instanceId: "fabric", spec: { command: "install_mods", args: { versionId: "fabric", items: [] } } }, T0);
    expect(tasksToStart([importTask("t1", "Fabric", { status: "running" }), mods], new Set())).toEqual([]);
    expect(isPhasedTask(importTask("t1", "Fabric"))).toBe(true);
  });

  it("来源读得懂却导入不了：原样重试必然同样失败；网络失败照常可重试，实例正在移动也不挡（导入建的是新实例）", () => {
    const failed = (code: string) => importTask("t1", "Fabric", { status: "failed", error: { code, message: "后端原文" }, finishedAt: T0 });
    expect(retryBlockedReason(failed("foreign_instance_unsupported"), GAME_DIR, new Set())).toBe(RETRY_REPEATS_REASON);
    expect(retryBlockedReason(failed("network_failed"), GAME_DIR, new Set(["fabric"]))).toBeNull();
  });
});

let instances: InstanceDto[];
let store: LauncherStore;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  resetRecorder(ipc);
  instances = [instanceDto("生存"), instanceDto("创造")];
  bootOverrides(ipc);
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
  const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
  ipc.overrides.set("get_instance_settings", () => settings);
  ipc.overrides.set("set_instance_settings", (args) => args.settings);
  store = await startedStore();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

const entry = (id: string) => store.getState().instances.find((i) => i.id === id);

function outcome(versionId: string): ForeignImportOutcomeDto {
  return { version_id: versionId, version_dir: `${GAME_DIR}/versions/${versionId}`, launcher: "prism", copied_files: 120, copied_bytes: 52_428_800, skipped_links: [], ignored: [] };
}

describe("从其他启动器导入：入队与落地", () => {
  it("入队一个 modpack 种类的任务，命令参数只有来源与实例名；执行时补上任务 id 与发起时的游戏目录，装好后写封面并通知", async () => {
    const run = deferred<ForeignImportOutcomeDto>();
    ipc.overrides.set("import_foreign_instance", () => run.promise);
    expect(await store.actions.importForeignInstance(SPEC)).toBe(NAME);
    await settle();

    const [task] = store.getState().tasks;
    expect(task).toMatchObject({
      kind: "modpack",
      status: "running",
      instanceId: NAME,
      title: `从 Prism Launcher 导入 ${NAME}`,
      detail: "1.21.1 · Fabric",
      spec: { command: "import_foreign_instance", args: { source: SOURCE, name: NAME } },
    });
    expect(callsOf(ipc, "import_foreign_instance")).toEqual([{ source: SOURCE, name: NAME, taskId: `${task.id}#1`, gameDir: GAME_DIR }]);
    expect(entry(NAME)).toMatchObject({ placeholder: true, status: "installing", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.9" });

    instances = [...instances, instanceDto(NAME, { mc_version: "1.21.1" })];
    run.resolve(outcome(NAME));
    await settle();
    expect(entry(NAME)).toMatchObject({ placeholder: false, status: "ready" });
    expect(callsOf(ipc, "set_instance_settings").map((a) => (a.settings as { cover: string | null }).cover)).toEqual(["grass"]);
    expect(store.getState().toasts.map((t) => t.title)).toContain(TASK_TOAST.imported(NAME, null).title);
  });

  it("不复制存档时命令参数带上 skipSaves；连着入队的几个名字互不相撞", async () => {
    ipc.overrides.set("import_foreign_instance", () => new Promise(() => {}));
    const official: ForeignInstanceRef = { kind: "official", data_dir: "C:\\Users\\player\\AppData\\Roaming\\.minecraft", file: "standard", profile: "fabric" };
    await store.actions.importForeignInstance({ ...SPEC, source: official, name: "最新版本" });
    await store.actions.importForeignInstance({ ...SPEC, source: official, name: "Fabric", skipSaves: true });
    await expect(store.actions.importForeignInstance({ ...SPEC, source: official, name: "fabric" })).rejects.toThrow(INSTANCE_NAME_ERROR.duplicate);
    await settle();

    expect(store.getState().tasks.map((t) => t.spec.args)).toEqual([
      { source: official, name: "最新版本" },
      { source: official, name: "Fabric", skipSaves: true },
    ]);
    expect(callsOf(ipc, "import_foreign_instance").map((a) => a.skipSaves)).toEqual([undefined, true]);
  });

  it("与已有实例同名（不分大小写）时不入队，抛出名称校验的原文", async () => {
    await expect(store.actions.importForeignInstance({ ...SPEC, name: "创造" })).rejects.toThrow(INSTANCE_NAME_ERROR.duplicate);
    expect(store.getState().tasks).toEqual([]);
    expect(callsOf(ipc, "import_foreign_instance")).toEqual([]);
  });

  it("失败后重读设置：后端删除半成品时一并清掉了配置里对这个名字的当前选中", async () => {
    ipc.overrides.set("import_foreign_instance", () => {
      throw new IpcError("foreign_instance_unsupported", "无法导入 C:\\instances\\樱花生存：不支持的加载器 liteloader");
    });
    const reads = callsOf(ipc, "get_config").length;
    await store.actions.importForeignInstance(SPEC);
    await settle();
    expect(store.getState().tasks[0]).toMatchObject({ status: "failed", error: { code: "foreign_instance_unsupported" } });
    expect(callsOf(ipc, "get_config")).toHaveLength(reads + 1);
  });

  it("失败留下的半成品改了名：重试跟到新名字，不在旧名字下再导入一份", async () => {
    ipc.overrides.set("import_foreign_instance", () => {
      throw new IpcError("network_failed", "连接超时");
    });
    await store.actions.importForeignInstance(SPEC);
    const incomplete: InstanceDto["incomplete"] = { kind: "modpack", outcome: "failed", started_at: T0, spec: null, error: { code: "network_failed", message: "连接超时" } };
    instances = [...instances, instanceDto(NAME, { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, incomplete })];
    await settle();
    const [failed] = store.getState().tasks;
    expect(failed.status).toBe("failed");

    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === NAME ? { ...i, id: "周末生存" } : i));
      return { id: "周末生存" };
    });
    await store.actions.renameInstance(NAME, "周末生存");
    expect(store.getState().tasks[0]).toMatchObject({ instanceId: "周末生存", spec: { args: { name: "周末生存" } } });

    store.actions.retryTask(failed.id);
    await settle();
    expect(callsOf(ipc, "import_foreign_instance").map((a) => a.name)).toEqual([NAME, "周末生存"]);
  });

  it("重启后恢复的导入任务：重试期间按命令参数推出占位项，并按有空位就固定排在侧栏末尾", async () => {
    const record: TaskRecordDto = {
      id: "t-old",
      kind: "modpack",
      title: `从 Prism Launcher 导入 ${NAME}`,
      detail: "1.21.1 · Fabric",
      instance_id: NAME,
      status: "running",
      progress: 0.3,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: null,
      created_at: T0 - 60_000,
      finished_at: null,
      game_dir: GAME_DIR,
      spec: { command: "import_foreign_instance", args: { source: SOURCE, name: NAME } },
    };
    store.stop();
    ipc.overrides.set("load_task_journal", () => ({ seq: 0, tasks: [record] }));
    store = await startedStore();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);

    ipc.overrides.set("import_foreign_instance", () => new Promise(() => undefined));
    store.actions.retryTask("t-old");
    await settle();
    expect(callsOf(ipc, "import_foreign_instance")).toHaveLength(1);
    // 恢复出来的任务只有命令参数：不知道版本与加载器
    expect(entry(NAME)).toMatchObject({ placeholder: true, status: "installing", mcVersion: null, loader: "vanilla" });
    expect(store.getState().sidebarPins).toEqual([NAME]);
  });
});

describe("读取 PCL、HMCL 版本设置后写入", () => {
  it("按当前游戏目录写入；有改动的实例设置与版本设置预览失效，实例列表重扫，返回有改动的实例", async () => {
    ipc.overrides.set("apply_launcher_settings", () => ({ applied: ["生存"] }));
    const fetched: string[] = [];
    const keys = ["settings:生存", "settings:创造", "foreign:launcher-settings"];
    const stops = keys.map((key) => resources.subscribe(key, async () => fetched.push(key), () => undefined));
    await settle();
    fetched.length = 0;
    const scans = callsOf(ipc, "list_instances").length;

    expect(await store.actions.applyLauncherSettings(["生存", "创造"])).toEqual(["生存"]);
    await settle();
    expect(callsOf(ipc, "apply_launcher_settings")).toEqual([{ gameDir: GAME_DIR, ids: ["生存", "创造"] }]);
    expect(fetched.sort()).toEqual(["foreign:launcher-settings", "settings:生存"].sort());
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    for (const stop of stops) stop();
  });

  it("写入中途失败：已落盘的实例不能停在旧状态，提交过的实例设置、预览失效并重扫实例列表，原错误照常抛出", async () => {
    ipc.overrides.set("apply_launcher_settings", () => {
      // 模拟后端先写完「生存」的隔离与内存，到「创造」时因占用中止
      instances = instances.map((inst) => (inst.id === "生存" ? { ...inst, memory_mb: 4096, isolated: true } : inst));
      throw new IpcError("instance_busy", "「创造」正在补全文件");
    });
    const fetched: string[] = [];
    const keys = ["settings:生存", "settings:创造", "foreign:launcher-settings"];
    const stops = keys.map((key) => resources.subscribe(key, async () => fetched.push(key), () => undefined));
    await settle();
    fetched.length = 0;
    const scans = callsOf(ipc, "list_instances").length;

    await expect(store.actions.applyLauncherSettings(["生存", "创造"])).rejects.toThrow("「创造」正在补全文件");
    await settle();
    expect(fetched.sort()).toEqual(["foreign:launcher-settings", "settings:创造", "settings:生存"].sort());
    expect(callsOf(ipc, "list_instances")).toHaveLength(scans + 1);
    expect(entry("生存")).toMatchObject({ memoryMb: 4096, isolated: true });
    for (const stop of stops) stop();
  });

  it("切换游戏目录后版本设置的预览重取：留着旧目录的预览再写入，会写进新目录的同名实例", async () => {
    const fetched: string[] = [];
    const stop = resources.subscribe("foreign:launcher-settings", async () => fetched.push("foreign:launcher-settings"), () => undefined);
    await settle();
    fetched.length = 0;
    ipc.overrides.set("set_game_directory", () => null);
    await store.actions.setGameDirectory("E:/HMCL/.minecraft");
    await settle();
    expect(fetched).toEqual(["foreign:launcher-settings"]);
    stop();
  });
});
