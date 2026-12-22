// @vitest-environment jsdom
// 资源库的截图、资源包与光影汇总跟着实例变：实例那边动了包、截图或实例本身，资源库再打开要重新读；反过来在资源库里动了，
// 实例页的列表也要重读。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import { GAME_EXIT_EVENT } from "../ipc/launch";
import type { InstanceDto } from "../ipc/instances";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, emit, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { deduplicatePacksToShared, importSharedPacks, promotePackToShared, removeGlobalPack, setSharedPackInstances, trashGlobalScreenshots } from "./queries/resource-hub";
import { resources } from "./resource";
import { screenshotsKey, trashScreenshots } from "./screenshots";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const GAME_DIR = "D:\\Games\\.minecraft";
const SHOTS = "resource-hub:screenshots";
const PACKS = "resource-hub:packs:resource_pack";
const SHADERS = "resource-hub:packs:shader";
const HUB = [SHOTS, PACKS, SHADERS] as const;

let store: LauncherStore;
let instances: InstanceDto[];

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_720_000_000_000);
  resetRecorder(ipc);
  instances = [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })];
  bootOverrides(ipc, { config: configDto({ game_dir: GAME_DIR }) });
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
  resources.clear();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

/** 看过一次再离开：条目留在缓存里没人订阅，再进来时还是 ready 就会原样沿用旧列表。 */
async function visited(keys: readonly string[]): Promise<void> {
  const stops = keys.map((key) => resources.subscribe(key, async () => `看过的 ${key}`, () => undefined));
  await settle();
  for (const stop of stops) stop();
  expect(keys.map((key) => resources.snapshot(key).status)).toEqual(keys.map(() => "ready"));
}

/** 给出的键里已经失效、再打开会重新读的那几个。 */
function stale(keys: readonly string[]): string[] {
  return keys.filter((key) => resources.snapshot(key).status !== "ready");
}

/** 正开着的页面：订阅这些键，返回值给出至今重取过至少一次的那几个（不算首次读取）。 */
async function watching(keys: readonly string[]): Promise<() => string[]> {
  const reads = new Map(keys.map((key) => [key, 0]));
  for (const key of keys) {
    resources.subscribe(
      key,
      async () => {
        reads.set(key, (reads.get(key) as number) + 1);
        return reads.get(key);
      },
      () => undefined,
    );
  }
  await settle();
  expect([...reads.values()]).toEqual(keys.map(() => 1));
  return () => keys.filter((key) => (reads.get(key) as number) > 1);
}

/** 实例里随工作目录换掉的各份数据。 */
const workingDirKeys = (id: string): string[] => [`content:${id}`, `content:${id}:packs`, screenshotsKey(id), `mods:${id}`, `mod-updates:${id}`, `pack-updates:${id}`, `memory-advice:${id}`, `game-settings-backup:${id}`, `world-backups:${id}:w1`];

const INSTANCE_SETTINGS = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };

describe("工作目录换了，正开着的页面重新读", () => {
  const all = [...workingDirKeys("生存"), ...workingDirKeys("创造"), "match:modrinth:sodium", "installed-sources", ...HUB];
  const survivalOnly = [...workingDirKeys("生存"), "match:modrinth:sodium", "installed-sources", ...HUB];

  it("在实例设置里直接改版本隔离：这个实例的各份与资源库重读，别的实例不动", async () => {
    ipc.overrides.set("get_instance_settings", () => INSTANCE_SETTINGS);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    const refetched = await watching(all);
    await store.actions.updateInstanceSettings("生存", { isolation: "disabled" });
    await settle();
    expect(refetched()).toEqual(survivalOnly);
  });

  it("改别的实例设置不重读", async () => {
    ipc.overrides.set("get_instance_settings", () => INSTANCE_SETTINGS);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    const refetched = await watching(all);
    await store.actions.updateInstanceSettings("生存", { memoryMb: 4096 });
    await settle();
    expect(refetched()).toEqual([]);
  });

  it("经任务切换版本隔离：Mod 一族同样重读", async () => {
    ipc.overrides.set("switch_isolation", () => ({ folders: [] }));
    const refetched = await watching(all);
    await store.actions.switchIsolation("生存", "enabled", [], true);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(refetched()).toEqual(survivalOnly);
  });

  it("改全局隔离档位：只有跟随全局的实例重读，实例列表重扫出新的隔离生效值", async () => {
    instances = [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true, isolation: "enabled" })];
    await store.actions.refreshInstances();
    ipc.overrides.set("update_config", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, isolated: false } : i));
      return null;
    });
    const refetched = await watching(all);
    await store.actions.updateSettings({ isolationPolicy: "disabled" });
    await settle();
    expect(refetched()).toEqual(survivalOnly);
    expect(store.getState().instances.map((i) => [i.id, i.isolated])).toEqual([
      ["生存", false],
      ["创造", true],
    ]);
  });

  it("没有实例跟随全局时改档位，什么都不重读", async () => {
    instances = instances.map((i) => ({ ...i, isolation: "enabled" }));
    await store.actions.refreshInstances();
    ipc.overrides.set("update_config", () => null);
    const refetched = await watching(all);
    await store.actions.updateSettings({ isolationPolicy: "disabled" });
    await settle();
    expect(refetched()).toEqual([]);
  });

  it("应用其他启动器的版本设置：写进去的实例重读", async () => {
    ipc.overrides.set("apply_launcher_settings", () => ({ applied: ["生存"] }));
    const refetched = await watching(all);
    expect(await store.actions.applyLauncherSettings(["生存", "创造"])).toEqual(["生存"]);
    await settle();
    expect(refetched()).toEqual(survivalOnly);
  });
});

describe("实例里的资源包与光影变了", () => {
  it("移除资源包中途失败：错误照常抛出，这个实例的列表与两份包的汇总重读", async () => {
    ipc.overrides.set("remove_pack", () => Promise.reject(new IpcError("io", "文件正被占用")));
    const refetched = await watching(["content:生存:packs", "pack-updates:生存", "content:创造:packs", ...HUB]);
    await expect(store.actions.removePack("生存", "resource_pack", "faithful")).rejects.toMatchObject({ code: "io" });
    await settle();
    expect(refetched()).toEqual(["content:生存:packs", "pack-updates:生存", PACKS, SHADERS]);
  });

  it("从发现页装好资源包：两份包的汇总重读，截图不动", async () => {
    await visited(HUB);
    ipc.overrides.set("install_resource", () => ({ resource_type: "resource_pack", world: null, file_name: "faithful.zip", replaced: [], active: false }));
    await store.actions.installResource({
      resourceType: "resource_pack",
      platform: "modrinth",
      projectId: "faithful",
      name: "Faithful",
      targets: [{ instanceId: "生存", fileVersionId: "r1", world: null, optional: [] }],
    });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([PACKS, SHADERS]);
  });

  it("在实例里移除资源包、改启用列表：汇总重读", async () => {
    ipc.overrides.set("remove_pack", () => null);
    ipc.overrides.set("set_resource_packs", () => null);
    await visited(HUB);
    await store.actions.removePack("生存", "resource_pack", "faithful.zip");
    expect(stale(HUB)).toEqual([PACKS, SHADERS]);

    await visited(HUB);
    await store.actions.setResourcePacks("生存", []);
    expect(stale(HUB)).toEqual([PACKS, SHADERS]);
  });

  it("整合包更新换了文件，做完与中途失败都重读", async () => {
    const choices = { restore_missing: [], keep_missing: [], adopt_pack: [] };
    const update = { instanceId: "创造", packName: "优化包", fromVersion: "6.4", target: { versionId: "fo-650", versionNumber: "6.5" }, planDigest: "d", confirmed: [], choices };
    await visited(HUB);
    ipc.overrides.set("update_modpack", () => Promise.reject(new IpcError("io", "磁盘已满")));
    await store.actions.updateModpack(update);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(stale(HUB)).toEqual([PACKS, SHADERS]);

    await visited(HUB);
    const version = { version_id: "fo-650", version_number: "6.5", name: "优化包 6.5", published_at: "2026-11-20T08:00:00Z" };
    ipc.overrides.set("update_modpack", () => ({ instance_id: "创造", version, history_id: "h-1", loader_changed: false, backup_ids: [], unlinked: [] }));
    await store.actions.retryTask(store.getState().tasks[0].id);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([PACKS, SHADERS]);
  });

  it("回滚升级：连同可能变了的工作目录，整份汇总重读", async () => {
    await visited(HUB);
    ipc.overrides.set("revert_instance_upgrade", () => Promise.reject(new IpcError("io", "文件正被占用")));
    await expect(store.actions.revertUpgrade("生存")).rejects.toMatchObject({ code: "io" });
    expect(stale(HUB)).toEqual([...HUB]);
  });
});

describe("实例多了、少了、换了名字", () => {
  it("改名：旧名字不再留在汇总里", async () => {
    await visited(HUB);
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
      return { id: "生存二" };
    });
    await store.actions.renameInstance("生存", "生存二");
    expect(stale(HUB)).toEqual([...HUB]);
  });

  it("删除", async () => {
    await visited(HUB);
    ipc.overrides.set("delete_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return { existed: true };
    });
    await store.actions.deleteInstance("生存", 0);
    expect(stale(HUB)).toEqual([...HUB]);
  });

  it("复制", async () => {
    await visited(HUB);
    ipc.overrides.set("clone_instance", () => {
      instances = [...instances, instanceDto("生存 副本", { isolated: true })];
      return { id: "生存", new_id: "生存 副本", bytes: 1, files: 1 };
    });
    await store.actions.cloneInstance("生存", "生存 副本");
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([...HUB]);
  });

  it("新建", async () => {
    await visited(HUB);
    ipc.overrides.set("install_version", () => {
      instances = [...instances, instanceDto("空岛", { isolated: true })];
      return { id: "空岛" };
    });
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    ipc.overrides.set("get_instance_settings", () => ({ description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false }));
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    await store.actions.createInstance({ name: "空岛", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([...HUB]);
  });

  it("移到别的游戏目录", async () => {
    await visited(HUB);
    ipc.overrides.set("move_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return { id: "生存", source: GAME_DIR, target: "E:\\HMCL\\.minecraft", target_name: "HMCL", registered: false, follow_ups: [] };
    });
    await store.actions.moveInstance("生存", GAME_DIR, "E:\\HMCL\\.minecraft", "HMCL");
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([...HUB]);
  });

  it("切换版本隔离换了工作目录", async () => {
    await visited(HUB);
    ipc.overrides.set("switch_isolation", () => ({ folders: [] }));
    await store.actions.switchIsolation("生存", "enabled", [], true);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(stale(HUB)).toEqual([...HUB]);
  });
});

it("游戏退出：这一局截的图与在游戏里改的包都要出现；正开着的资源库每一份只重取一次", async () => {
  const fetches: Record<string, number> = {};
  const stops = HUB.map((key) =>
    resources.subscribe(
      key,
      async () => {
        fetches[key] = (key in fetches ? fetches[key] : 0) + 1;
        return fetches[key];
      },
      () => undefined,
    ),
  );
  await settle();
  emit(GAME_EXIT_EVENT, { session_id: "launch-生存", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 1_800_000 });
  await settle();
  expect(fetches).toEqual({ [SHOTS]: 2, [PACKS]: 2, [SHADERS]: 2 });
  for (const stop of stops) stop();
});

describe("共用截图", () => {
  const shared = [screenshotsKey("生存"), screenshotsKey("创造")];

  it("切换开关：各实例与资源库的截图重读，资源包不动", async () => {
    ipc.overrides.set("update_config", () => null);
    const refetched = await watching([...shared, "content:生存:packs", ...HUB]);
    await store.actions.updateSettings({ sharedScreenshots: true });
    await settle();
    expect(refetched()).toEqual([...shared, SHOTS]);
  });

  it("游戏退出：接到共用文件夹的别的实例也看得到这一局的截图，一起重读", async () => {
    const refetched = await watching(shared);
    emit(GAME_EXIT_EVENT, { session_id: "launch-生存", version_id: "生存", exit_code: 0, crashed: false, killed: false, duration_ms: 1_800_000 });
    await settle();
    expect(refetched()).toEqual(shared);
  });
});

describe("截图移至回收站", () => {
  const shared = [screenshotsKey("生存"), screenshotsKey("创造")];

  it("资源库里移走共用的截图：看得到它的实例都重读，别的实例不动", async () => {
    const other = screenshotsKey("空岛");
    await visited([SHOTS, ...shared, other]);
    ipc.overrides.set("trash_global_screenshots", () => 1);
    expect(await trashGlobalScreenshots([{ instance_id: "生存", file_name: "a.png" }], ["生存", "创造"])).toBe(1);
    expect(callsOf(ipc, "trash_global_screenshots")).toEqual([{ items: [{ instance_id: "生存", file_name: "a.png" }] }]);
    expect(stale([SHOTS, ...shared, other])).toEqual([SHOTS, ...shared]);
  });

  it("资源库里移到一半失败：错误照常抛出，列表同样重读", async () => {
    await visited([SHOTS, ...shared]);
    ipc.overrides.set("trash_global_screenshots", () => Promise.reject(new IpcError("io", "文件正被占用")));
    await expect(trashGlobalScreenshots([{ instance_id: "生存", file_name: "a.png" }], ["生存", "创造"])).rejects.toMatchObject({ code: "io" });
    expect(stale([SHOTS, ...shared])).toEqual([SHOTS, ...shared]);
  });

  it("实例页里移走截图：各实例与资源库的截图重读，包不动", async () => {
    ipc.overrides.set("trash_screenshots", () => 1);
    const refetched = await watching([...shared, ...HUB]);
    expect(await trashScreenshots("生存", ["a.png"], ["生存", "创造"])).toBe(1);
    await settle();
    expect(refetched()).toEqual([...shared, SHOTS]);
  });

  it("实例页里移到一半失败：错误照常抛出，各实例的列表同样重读", async () => {
    ipc.overrides.set("trash_screenshots", () => Promise.reject(new IpcError("io", "文件正被占用")));
    const refetched = await watching(shared);
    await expect(trashScreenshots("生存", ["a.png", "b.png"], ["生存", "创造"])).rejects.toMatchObject({ code: "io" });
    await settle();
    expect(refetched()).toEqual(shared);
  });
});

describe("资源库里改包的命令中途失败", () => {
  it.each([
    ["import_shared_packs", () => importSharedPacks("resource_pack", ["D:/a.zip"], ["生存"])],
    ["promote_pack_to_shared", () => promotePackToShared("resource_pack", "生存", "a.zip", ["创造"])],
    ["set_shared_pack_instances", () => setSharedPackInstances("resource_pack", "a.zip", ["生存", "创造"])],
    ["deduplicate_packs_to_shared", () => deduplicatePacksToShared("resource_pack")],
    ["remove_global_pack", () => removeGlobalPack("resource_pack", "a.zip", [{ instance_id: "生存", file_name: "a.zip" }], true)],
  ])("%s：错误照常抛出，已经落盘的那部分重读得到，另一种包不动", async (command, write) => {
    const touched = [PACKS, "content:生存", "pack-updates:生存"];
    await visited([...touched, SHADERS]);
    ipc.overrides.set(command, () => Promise.reject(new IpcError("io", "文件正被占用")));
    await expect(write()).rejects.toMatchObject({ code: "io" });
    expect(stale([...touched, SHADERS])).toEqual(touched);
  });
});
