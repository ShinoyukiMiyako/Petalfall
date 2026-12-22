// @vitest-environment jsdom
// 直达游戏（进入存档、加入服务器）与普通启动共用一条拦截链：每一处拦截之后继续时都要带着同一个 quickPlay，
// 失败重试也带着它；固定服务器记住的实例经同一条读改写链写入，写完让服务器查询失效。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AccountDto } from "../ipc/accounts";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { QuickPlayArg } from "../ipc/launch";
import type { PinnedServerDto } from "../ipc/system";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { resources } from "./resource";
import { activeSessions } from "./selectors";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const WORLD: QuickPlayArg = { kind: "singleplayer", world_dir_name: "New World" };
const SERVER: QuickPlayArg = { kind: "multiplayer", address: "play.example:25570" };

let instances: InstanceDto[];
let accounts: AccountDto[];
let store: LauncherStore | null;

async function boot(): Promise<LauncherStore> {
  bootOverrides(ipc, { accounts, instances });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("list_accounts", () => accounts);
  ipc.overrides.set("current_account", () => (accounts.length === 0 ? null : accounts[0]));
  store = await startedStore();
  return store;
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(1_720_000_000_000);
  resetRecorder(ipc);
  instances = [instanceDto("生存"), instanceDto("创造"), instanceDto("坏了", { status: "broken", broken_reason: { kind: "missing_json" }, quick_play: null })];
  accounts = [accountDto()];
  store = null;
});
afterEach(() => {
  store?.stop();
  vi.useRealTimers();
});

describe("直达走与启动相同的拦截链", () => {
  it("直接启动：launch_game 收到这次的 quickPlay，会话记下它；普通启动显式传 null", async () => {
    const s = await boot();
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await s.actions.quickPlay("生存", WORLD);
    const [session] = s.getState().sessions;
    expect(callsOf(ipc, "launch_game")).toEqual([
      { taskId: session.taskId, versionId: "生存", accountUuid: "00000000-0000-0000-0000-00000000a001", offlineFallback: false, skipPreLaunch: false, offlineName: null, quickPlay: WORLD },
    ]);
    expect(s.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "running", quickPlay: WORLD }]);
  });

  it("同一实例已在启动：再点直达不重复启动，也不弹确认", async () => {
    const s = await boot();
    const launched = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", () => launched.promise);
    const first = s.actions.quickPlay("生存", WORLD);
    await settle();
    await s.actions.quickPlay("生存", SERVER);
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
    expect(s.getState().launchPrompt).toBeNull();
    launched.resolve({ pid: 1 });
    await first;
  });

  it("还没有账户：先弹登录，意图带着 quickPlay；添加离线账户后自动继续，launch_game 收到同一个 quickPlay", async () => {
    accounts = [];
    const s = await boot();
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await s.actions.quickPlay("生存", SERVER);
    expect(s.getState().login).toEqual({ kind: "no_account", intent: { kind: "launch", instanceId: "生存", quickPlay: SERVER } });
    expect(callsOf(ipc, "launch_game")).toEqual([]);

    const intent = s.getState().login?.intent;
    if (intent === undefined) throw new Error("没有登录意图");
    await s.actions.openLogin("offline", intent);
    const created = accountDto({ uuid: "off-1", name: "Alex" });
    ipc.overrides.set("create_offline_account", () => {
      accounts = [created];
      return created;
    });
    await s.actions.addOfflineAccount("Alex");
    await settle();
    expect(s.getState().login).toBeNull();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: "生存", accountUuid: "off-1", quickPlay: SERVER })]);
    expect(s.getState().sessions).toMatchObject([{ instanceId: "生存", quickPlay: SERVER, accountName: "Alex" }]);
  });

  it("别的实例在跑、用着同一账户：同号确认带着这次的 quickPlay；取消什么都不启动，确认后以同一个 quickPlay 再开一局", async () => {
    accounts = [accountDto({ account_type: "microsoft" })];
    instances = instances.map((i) => ({ ...i, isolated: true }));
    const s = await boot();
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await s.actions.launch("创造");
    const [other] = s.getState().sessions;
    await s.actions.quickPlay("生存", WORLD);
    expect(s.getState().launchPrompt).toEqual({ instanceId: "生存", sharedWith: "创造", accountName: "Steve", quickPlay: WORLD , skipPreLaunch: false });

    await s.actions.resolveLaunchPrompt(false);
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
    expect(s.getState().sessions).toEqual([other]);

    await s.actions.quickPlay("生存", WORLD);
    await s.actions.resolveLaunchPrompt(true);
    await settle();
    expect(callsOf(ipc, "stop_game")).toEqual([]);
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.quickPlay])).toEqual([
      ["创造", null],
      ["生存", WORLD],
    ]);
    expect(s.getState().sessions).toMatchObject([
      { instanceId: "创造", phase: "running" },
      { instanceId: "生存", phase: "running", quickPlay: WORLD },
    ]);
  });

  describe("别的实例在运行时点失败通知上的重试", () => {
    const unrepairable = instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null });
    const repairable = instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } });

    /** 「生存」以 first 启动失败，留下带重试的通知；接着「创造」开起来在运行。返回那条通知上的重试。 */
    async function staleRetry(s: LauncherStore, first: QuickPlayArg | null) {
      ipc.overrides.set("launch_game", (args) => {
        if (args.versionId === "生存") throw new IpcError("files_offline", "还缺文件", { count: 3 });
        return { pid: 1 };
      });
      await (first === null ? s.actions.launch("生存") : s.actions.quickPlay("生存", first));
      const retry = s.getState().toasts.find((t) => t.tone === "error")?.action;
      if (retry === undefined || !("run" in retry)) throw new Error("启动失败的通知应带重试");
      expect(retry.errorTitle).toBe("「生存」启动失败");
      await s.actions.launch("创造");
      // 「生存」的失败卡不被「创造」这一局顶掉
      expect(s.getState().sessions).toMatchObject([
        { instanceId: "生存", phase: "failed" },
        { instanceId: "创造", phase: "running" },
      ]);
      return retry;
    }

    it.each<[string, QuickPlayArg | null, (s: LauncherStore) => Promise<void>, string]>([
      [
        "实例已重扫成无法通过补全修复：报出后端给的原因原文",
        null,
        async (s) => {
          instances = instances.map((i) => (i.id === "生存" ? unrepairable : i));
          await s.actions.refreshInstances();
        },
        "缺少版本 JSON，且未记录原先安装的内容",
      ],
      [
        "实例正在补全：报实例还在安装",
        null,
        async (s) => {
          // 补全一直不返回：实例停在安装中
          ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
          await s.actions.repairInstance("生存");
        },
        "实例仍在安装",
      ],
      [
        "直达失败、实例已重扫成修得好的损坏：报先修复",
        WORLD,
        async (s) => {
          instances = instances.map((i) => (i.id === "生存" ? repairable : i));
          await s.actions.refreshInstances();
        },
        "实例需要先修复",
      ],
    ])("%s；不弹确认，也不结束正在跑的那一局", async (_name, first, change, reason) => {
      const s = await boot();
      const retry = await staleRetry(s, first);
      await change(s);
      await settle();
      const repairsBefore = callsOf(ipc, "repair_instance").length;

      await expect(Promise.resolve().then(() => retry.run())).rejects.toMatchObject({ message: reason });
      await settle();
      expect(s.getState().launchPrompt).toBeNull();
      expect(callsOf(ipc, "stop_game")).toEqual([]);
      expect(activeSessions(s.getState())).toMatchObject([{ instanceId: "创造", phase: "running" }]);
      expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存", "创造"]);
      expect(callsOf(ipc, "repair_instance")).toHaveLength(repairsBefore);
    });

    it("实例已重扫成修得好的损坏、普通启动的重试，此实例隔离：直接转成修复并启动，不结束正在跑的那一局", async () => {
      const s = await boot();
      const retry = await staleRetry(s, null);
      instances = instances.map((i) => (i.id === "生存" ? { ...repairable, isolated: true } : i));
      await s.actions.refreshInstances();
      await settle();
      ipc.overrides.set("repair_instance", () => new Promise(() => undefined));

      await retry.run();
      await settle();
      expect(s.getState().launchPrompt).toBeNull();
      expect(callsOf(ipc, "stop_game")).toEqual([]);
      expect(s.getState().tasks.filter((t) => t.spec.command === "repair_instance").map((t) => t.instanceId)).toEqual(["生存"]);
      expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["生存"]);
      expect(activeSessions(s.getState())).toMatchObject([{ instanceId: "创造", phase: "running" }]);
      // 补全还没完成，接着的启动还没开始
      expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存", "创造"]);
    });

    it("实例已重扫成修得好的损坏、普通启动的重试，与在跑的那一局共用游戏目录：报出出路，不排补全", async () => {
      const s = await boot();
      const retry = await staleRetry(s, null);
      instances = instances.map((i) => (i.id === "生存" ? repairable : i));
      await s.actions.refreshInstances();
      await settle();

      await expect(Promise.resolve().then(() => retry.run())).rejects.toMatchObject({ message: "「创造」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行" });
      await settle();
      expect(s.getState().tasks).toEqual([]);
      expect(callsOf(ipc, "repair_instance")).toEqual([]);
      expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存", "创造"]);
    });

    it.each<[string, QuickPlayArg | null, (s: LauncherStore) => Promise<void>, string]>([
      [
        "实例被重扫成补全修不好",
        null,
        async (s) => {
          instances = instances.map((i) => (i.id === "生存" ? unrepairable : i));
          await s.actions.refreshInstances();
        },
        "缺少版本 JSON，且未记录原先安装的内容",
      ],
      [
        "实例开始补全",
        null,
        async (s) => {
          ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
          await s.actions.repairInstance("生存");
        },
        "实例仍在安装",
      ],
      [
        "带着直达、实例被重扫成修得好的损坏",
        WORLD,
        async (s) => {
          instances = instances.map((i) => (i.id === "生存" ? repairable : i));
          await s.actions.refreshInstances();
        },
        "实例需要先修复",
      ],
    ])("同号确认框开着的工夫%s：点确认报出原因，不启动也不排补全", async (_name, quickPlay, change, reason) => {
      accounts = [accountDto({ account_type: "microsoft" })];
      instances = instances.map((i) => ({ ...i, isolated: true }));
      const s = await boot();
      ipc.overrides.set("launch_game", () => ({ pid: 1 }));
      await s.actions.launch("创造");
      const [other] = s.getState().sessions;
      await (quickPlay === null ? s.actions.launch("生存") : s.actions.quickPlay("生存", quickPlay));
      expect(s.getState().launchPrompt).toEqual({ instanceId: "生存", sharedWith: "创造", accountName: "Steve", quickPlay , skipPreLaunch: false });
      await change(s);
      await settle();
      const repairsBefore = callsOf(ipc, "repair_instance").length;

      await expect(s.actions.resolveLaunchPrompt(true)).rejects.toMatchObject({ message: reason });
      await settle();
      expect(s.getState().launchPrompt).toBeNull();
      expect(activeSessions(s.getState())).toMatchObject([{ taskId: other.taskId, instanceId: "创造", phase: "running" }]);
      expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["创造"]);
      expect(callsOf(ipc, "repair_instance")).toHaveLength(repairsBefore);
    });
  });

  it("损坏的实例不提供直达：报给玩家先修复，不启动也不排补全；普通启动照旧转成修复并启动", async () => {
    const s = await boot();
    await expect(s.actions.quickPlay("坏了", SERVER)).rejects.toMatchObject({ message: "实例需要先修复" });
    expect(callsOf(ipc, "launch_game")).toEqual([]);
    expect(s.getState().tasks).toEqual([]);
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await s.actions.launch("坏了");
    expect(s.getState().tasks.map((t) => t.spec.command)).toEqual(["repair_instance"]);
  });

  it("直达失败后点重试、实例已重扫成修得好的损坏：按启动失败的标题报先修复，不启动也不排补全", async () => {
    const s = await boot();
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("files_offline", "还缺文件", { count: 3 });
    });
    await s.actions.quickPlay("生存", WORLD);
    const [failed] = s.getState().sessions;
    expect(failed).toMatchObject({ instanceId: "生存", phase: "failed", quickPlay: WORLD });
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }) : i));
    await s.actions.refreshInstances();
    await settle();
    const toast = s.getState().toasts.find((t) => t.tone === "error");
    if (toast === undefined || toast.action === undefined) throw new Error("直达失败的通知应带重试");
    for (const retry of [s.actions.failureFix(failed.taskId, "retry"), toast.action]) {
      if (!("run" in retry)) throw new Error("重试应是命令类修复动作");
      expect(retry.errorTitle).toBe("「生存」启动失败");
      await expect(Promise.resolve().then(() => retry.run())).rejects.toMatchObject({ message: "实例需要先修复" });
    }
    await settle();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(s.getState().tasks).toEqual([]);
  });

  it.each<[string, Partial<InstanceDto>, string]>([
    [
      "后端说无法通过补全修复：报出后端给的原因原文",
      { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null, quick_play: null },
      "缺少版本 JSON，且未记录原先安装的内容",
    ],
    [
      "整合包没导入完：报出重新导入那一句",
      { incomplete: { kind: "modpack", outcome: "pending", started_at: 1_719_999_000_000, spec: null, error: null } },
      "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。",
    ],
    [
      "整合包没导入完、版本 JSON 也不可用，后端报了它那句原因：照样报重新导入那一句",
      {
        status: "broken",
        broken_reason: { kind: "missing_json" },
        unrepairable: { kind: "modpack" },
        incomplete: { kind: "modpack", outcome: "pending", started_at: 1_719_999_000_000, spec: null, error: null },
        mc_version: null,
        quick_play: null,
      },
      "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。",
    ],
  ])("补全修不好的损坏实例（%s）：普通启动不转成修复并启动，直达也不说先修复，不排补全也不启动", async (_name, over, reason) => {
    instances = [instanceDto("旧档", over)];
    const s = await boot();
    await expect(s.actions.launch("旧档")).rejects.toMatchObject({ message: reason });
    // 直达的重试也会走到这里：同样报原因，不是给开发者看的「入口不应提供直达」
    await expect(s.actions.quickPlay("旧档", WORLD)).rejects.toMatchObject({ message: reason });
    await settle();
    expect(s.getState().tasks).toEqual([]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("安装中的实例：直达与启动一样报实例还在安装，不是给开发者看的话", async () => {
    instances = [instanceDto("生存", { activity: "installing" })];
    const s = await boot();
    await expect(s.actions.quickPlay("生存", WORLD)).rejects.toMatchObject({ message: "实例仍在安装" });
    await expect(s.actions.launch("生存")).rejects.toMatchObject({ message: "实例仍在安装" });
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("版本不支持、存档不在：不是启动失败码，清掉乐观会话后原样抛给入口", async () => {
    const s = await boot();
    for (const error of [
      new IpcError("quick_play_unsupported", "版本 生存 不支持直接进入存档（1.20 之前的版本没有 Quick Play）", { version_id: "生存", mode: "singleplayer" }),
      new IpcError("world_not_found", "未找到实例 生存 中的存档 New World", { version_id: "生存", world: "New World" }),
    ]) {
      ipc.overrides.set("launch_game", () => {
        throw error;
      });
      await expect(s.actions.quickPlay("生存", WORLD)).rejects.toMatchObject({ code: error.code, message: error.message });
      expect(s.getState().sessions).toEqual([]);
    }
    expect(s.getState().toasts.filter((t) => t.tone === "error")).toEqual([]);
  });

  it("存档不在：这个实例的存档列表重取，被移走的那一行不再留着让人再点；版本不支持不重取", async () => {
    const s = await boot();
    const fetched: string[] = [];
    const stops = ["content:生存", "content:创造"].map((key) => resources.subscribe(key, async () => fetched.push(key), () => undefined));
    await settle();
    fetched.length = 0;

    ipc.overrides.set("launch_game", () => {
      throw new IpcError("quick_play_unsupported", "版本 生存 不支持直接进入存档（1.20 之前的版本没有 Quick Play）", { version_id: "生存", mode: "singleplayer" });
    });
    await expect(s.actions.quickPlay("生存", WORLD)).rejects.toMatchObject({ code: "quick_play_unsupported" });
    await settle();
    expect(fetched).toEqual([]);

    ipc.overrides.set("launch_game", () => {
      throw new IpcError("world_not_found", "未找到实例 生存 中的存档 New World", { version_id: "生存", world: "New World" });
    });
    await expect(s.actions.quickPlay("生存", WORLD)).rejects.toMatchObject({ code: "world_not_found" });
    await settle();
    expect(fetched).toEqual(["content:生存"]);
    stops.forEach((stop) => stop());
  });

  it("启动失败后重试带着同一个 quickPlay", async () => {
    const s = await boot();
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口");
    });
    await s.actions.quickPlay("生存", SERVER);
    const [failed] = s.getState().sessions;
    expect(failed).toMatchObject({ phase: "failed", quickPlay: SERVER });
    const retry = s.actions.failureFix(failed.taskId, "retry");
    if (!("run" in retry)) throw new Error("重试应是命令类修复动作");
    ipc.overrides.set("launch_game", () => ({ pid: 2 }));
    await retry.run();
    expect(callsOf(ipc, "launch_game").map((a) => a.quickPlay)).toEqual([SERVER, SERVER]);
  });

  it("登录失效后「重新登录」：登录意图带着这一局的 quickPlay，登录成功后继续的仍是同一个直达目标", async () => {
    accounts = [
      accountDto({ uuid: "ls-1", name: "Yuki", account_type: "authlib_injector", auth_server: "LittleSkin", server_url: "https://littleskin.example/api/yggdrasil", username: "yuki@example.com" }),
    ];
    const s = await boot();
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("account_relogin", "Yuki 的登录已失效", { account: "Yuki" });
    });
    await s.actions.quickPlay("生存", SERVER);
    const [failed] = s.getState().sessions;
    expect(failed).toMatchObject({ phase: "failed", quickPlay: SERVER, failure: { code: "account_relogin" } });
    const relogin = s.actions.failureFix(failed.taskId, "relogin");
    if (!("run" in relogin)) throw new Error("重新登录应是命令类修复动作");
    await relogin.run();
    expect(s.getState().login).toMatchObject({ kind: "authlib", intent: { kind: "launch", instanceId: "生存", quickPlay: SERVER } });
  });

  it("指定的 Java 不在了「改为自动选择」：改完设置立即重新启动，带着同一个 quickPlay", async () => {
    const s = await boot();
    const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "C:/jdk/bin/java.exe", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("java_pinned_missing", "指定的 Java 不存在", { path: "C:/jdk/bin/java.exe", pinned_by: "instance" });
    });
    await s.actions.quickPlay("生存", WORLD);
    const [failed] = s.getState().sessions;
    expect(failed).toMatchObject({ phase: "failed", quickPlay: WORLD, failure: { code: "java_pinned_missing" } });
    const auto = s.actions.failureFix(failed.taskId, "auto_java");
    if (!("run" in auto)) throw new Error("改为自动选择应是命令类修复动作");
    ipc.overrides.set("launch_game", () => ({ pid: 2 }));
    await auto.run();
    expect(callsOf(ipc, "set_instance_settings")).toEqual([expect.objectContaining({ id: "生存", settings: expect.objectContaining({ java: "auto" }) })]);
    expect(callsOf(ipc, "launch_game").map((a) => a.quickPlay)).toEqual([WORLD, WORLD]);
  });
});

describe("全局默认 Java 的修复动作", () => {
  it("默认 Java 版本不够「默认 Java 改回自动」：改完设置立即重新启动，带着同一个 quickPlay", async () => {
    const launcher = await boot();
    let fails = true;
    ipc.overrides.set("launch_game", () => {
      if (!fails) return { pid: 7 };
      fails = false;
      throw new IpcError("java_too_old", "设置里固定的默认 Java 17 无法运行 Minecraft 1.21.1，至少需要 Java 21", {
        current: 17,
        major: 21,
        mc_version: "1.21.1",
        pinned_by: "global",
      });
    });
    await launcher.actions.quickPlay("生存", WORLD);
    const [failed] = launcher.getState().sessions;
    const fix = launcher.actions.failureFix(failed.taskId, "auto_default_java");
    if (!("run" in fix)) throw new Error("改回自动选择应是命令类修复动作");
    await fix.run();
    expect(callsOf(ipc, "update_config").filter((a) => "defaultJava" in a)).toEqual([{ defaultJava: "auto" }]);
    expect(callsOf(ipc, "launch_game").map((a) => a.quickPlay)).toEqual([WORLD, WORLD]);
  });
});

describe("固定服务器记住的实例", () => {
  let stored: PinnedServerDto[];

  beforeEach(() => {
    stored = [{ name: "晨星", address: "play.example", instance: null }];
    ipc.overrides.set("list_pinned_servers", () => stored);
    ipc.overrides.set("set_pinned_servers", (args) => {
      stored = args.servers as PinnedServerDto[];
      return stored;
    });
    ipc.overrides.set("set_pinned_server_instance", (args) => {
      stored = stored.map((p) => (p.address === args.address ? { ...p, instance: args.instance as string | null } : p));
      return stored;
    });
  });

  const watchServers = () => {
    const fetched: string[] = [];
    const stops = ["servers:pinned", "servers:known"].map((key) => resources.subscribe(key, async () => fetched.push(key), () => undefined));
    return { fetched, stop: () => stops.forEach((stop) => stop()) };
  };

  it("记住与忘掉：参数原样交给后端，写完服务器查询重取", async () => {
    const s = await boot();
    const watch = watchServers();
    await settle();
    watch.fetched.length = 0;
    await s.actions.setPinnedServerInstance("play.example", "生存");
    await settle();
    expect(callsOf(ipc, "set_pinned_server_instance")).toEqual([{ address: "play.example", instance: "生存" }]);
    expect(watch.fetched.sort()).toEqual(["servers:known", "servers:pinned"]);
    await s.actions.setPinnedServerInstance("play.example", null);
    expect(callsOf(ipc, "set_pinned_server_instance").at(-1)).toEqual({ address: "play.example", instance: null });
    expect(stored).toEqual([{ name: "晨星", address: "play.example", instance: null }]);
    watch.stop();
  });

  it("与固定的读改写排在同一条链上：先排的切换写完，才写记住的实例；写入失败原样抛出，查询不失效", async () => {
    const s = await boot();
    const order: string[] = [];
    const gate = deferred<void>();
    ipc.overrides.set("set_pinned_servers", async (args) => {
      await gate.promise;
      order.push("set_pinned_servers");
      stored = args.servers as PinnedServerDto[];
      return stored;
    });
    ipc.overrides.set("set_pinned_server_instance", () => {
      order.push("set_pinned_server_instance");
      throw new IpcError("server_not_pinned", "服务器「new.example」未固定", { address: "new.example" });
    });
    const toggle = s.actions.togglePinServer({ name: "新", address: "new.example", instance: "生存" });
    const remember = s.actions.setPinnedServerInstance("new.example", "生存");
    await settle();
    expect(order).toEqual([]);
    gate.resolve();
    await toggle;
    await expect(remember).rejects.toMatchObject({ code: "server_not_pinned" });
    expect(order).toEqual(["set_pinned_servers", "set_pinned_server_instance"]);
    // 新固定的服务器不带调用方给的实例：加入用的实例只能经实例选择记住
    expect(stored.at(-1)).toEqual({ name: "新", address: "new.example", instance: null });
  });

  it("实例改名、删除成功后让服务器查询失效：后端已把记住的实例跟着改掉或清空", async () => {
    const s = await boot();
    const watch = watchServers();
    await settle();
    watch.fetched.length = 0;
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
      return { id: "生存二" };
    });
    await s.actions.renameInstance("生存", "生存二");
    await settle();
    expect(watch.fetched.sort()).toEqual(["servers:known", "servers:pinned"]);

    watch.fetched.length = 0;
    ipc.overrides.set("delete_instance", () => {
      instances = instances.filter((i) => i.id !== "生存二");
      return { existed: true };
    });
    await s.actions.deleteInstance("生存二", 0);
    await settle();
    expect(watch.fetched.sort()).toEqual(["servers:known", "servers:pinned"]);
    watch.stop();
  });
});
