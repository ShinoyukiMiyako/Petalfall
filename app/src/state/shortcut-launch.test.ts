// @vitest-environment jsdom
// 从桌面快捷方式来的启动请求：参数无效、实例已不在时说明原因且不启动；快捷方式记下的游戏目录不是当前的，先切过去再找实例
// （几个目录里的同名实例不认错），有游戏在运行时不切；之后照常走启动的拦截链。创建快捷方式带上直达目标与名称，成功后弹通知。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SHORTCUT_COPY } from "../copy/shortcut";
import type { ConfigDto } from "../ipc/config";
import type { InstanceDto } from "../ipc/instances";
import type { QuickPlayArg } from "../ipc/launch";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, startedStore } from "../test/launcher";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const HOME = "D:/Games/.minecraft";
const OTHER = "E:/Other/.minecraft";
const WORLD: QuickPlayArg = { kind: "singleplayer", world_dir_name: "New World" };

let config: ConfigDto;
let byDir: Record<string, InstanceDto[]>;
let store: LauncherStore | null;

async function boot(): Promise<LauncherStore> {
  bootOverrides(ipc, { config, instances: byDir[config.game_dir] });
  ipc.overrides.set("get_config", () => config);
  ipc.overrides.set("list_instances", () => byDir[config.game_dir]);
  ipc.overrides.set("set_game_directory", (args) => {
    config = configDto({ game_dir: args.path as string });
    return null;
  });
  ipc.overrides.set("launch_game", () => ({ pid: 1 }));
  store = await startedStore();
  return store;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  config = configDto({ game_dir: HOME });
  byDir = {
    [HOME]: [instanceDto("生存"), instanceDto("创造")],
    [OTHER]: [instanceDto("生存", { quick_play: { singleplayer: true, multiplayer: true } })],
  };
  store = null;
});
afterEach(() => {
  store?.stop();
  vi.useRealTimers();
});

describe("从快捷方式启动", () => {
  it("同一游戏目录：不切目录，直达目标原样交给启动", async () => {
    const s = await boot();
    await s.actions.launchFromShortcut({ kind: "instance", version_id: "生存", game_dir: "d:\\games\\.minecraft\\", quick_play: WORLD });
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toMatchObject([{ versionId: "生存", quickPlay: WORLD }]);
  });

  it("另一个游戏目录里的同名实例：先切到那个目录再启动", async () => {
    const s = await boot();
    await s.actions.launchFromShortcut({ kind: "instance", version_id: "生存", game_dir: OTHER, quick_play: null });
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: OTHER }]);
    expect(s.getState().settings?.gameDir).toBe(OTHER);
    expect(callsOf(ipc, "launch_game")).toMatchObject([{ versionId: "生存", quickPlay: null }]);
  });

  it("另一个游戏目录里已没有这个实例（删除、改名或移走）：切回原来的目录，说明原因，不启动", async () => {
    const s = await boot();
    await expect(s.actions.launchFromShortcut({ kind: "instance", version_id: "创造", game_dir: OTHER, quick_play: null })).rejects.toThrow(SHORTCUT_COPY.instanceGone("创造"));
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: OTHER }, { path: HOME }]);
    expect(s.getState().settings?.gameDir).toBe(HOME);
    expect(s.getState().instances.map((i) => i.id)).toEqual(["生存", "创造"]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("实例已被删除或改名：说明原因，不启动", async () => {
    const s = await boot();
    await expect(s.actions.launchFromShortcut({ kind: "instance", version_id: "旧名字", game_dir: HOME, quick_play: null })).rejects.toThrow(SHORTCUT_COPY.instanceGone("旧名字"));
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("参数无效：说明原因，不切目录也不启动", async () => {
    const s = await boot();
    await expect(s.actions.launchFromShortcut({ kind: "invalid" })).rejects.toThrow(SHORTCUT_COPY.invalid);
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("当前目录有游戏在运行：不切到快捷方式的目录，说明原因", async () => {
    const s = await boot();
    await s.actions.launch("创造");
    expect(s.getState().sessions).toMatchObject([{ instanceId: "创造", phase: "running" }]);
    await expect(s.actions.launchFromShortcut({ kind: "instance", version_id: "生存", game_dir: OTHER, quick_play: null })).rejects.toThrow(SHORTCUT_COPY.otherDirectoryBusy);
    expect(callsOf(ipc, "set_game_directory")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toMatchObject([{ versionId: "创造" }]);
  });

  it("只有 Java 在下载：不碰游戏目录，照常切到快捷方式的目录再启动", async () => {
    const s = await boot();
    ipc.overrides.set("install_java", () => new Promise(() => undefined));
    await s.actions.installJava(21);
    expect(s.getState().tasks.map((t) => t.spec.command)).toEqual(["install_java"]);
    await s.actions.launchFromShortcut({ kind: "instance", version_id: "生存", game_dir: OTHER, quick_play: null });
    expect(callsOf(ipc, "set_game_directory")).toEqual([{ path: OTHER }]);
    expect(callsOf(ipc, "launch_game")).toMatchObject([{ versionId: "生存" }]);
  });
});

describe("创建桌面快捷方式", () => {
  it("带上直达目标与显示名，成功后通知用的是这个名字", async () => {
    const s = await boot();
    ipc.overrides.set("create_desktop_shortcut", () => "C:\\Users\\Player\\Desktop\\生存 - New World.lnk");
    await s.actions.createDesktopShortcut("生存", WORLD, "生存 - New World");
    expect(callsOf(ipc, "create_desktop_shortcut")).toEqual([{ versionId: "生存", quickPlay: WORLD, name: "生存 - New World" }]);
    expect(s.getState().toasts).toMatchObject([{ tone: "success", title: SHORTCUT_COPY.created("生存 - New World") }]);
  });
});
