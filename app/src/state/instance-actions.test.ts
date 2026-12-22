// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ACTION_ERROR, MODPACK_REIMPORT_COPY, TASK_TEXT, TASK_TOAST } from "../copy/flows";
import type { AccountDto } from "../ipc/accounts";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { TaskRecordDto } from "../ipc/tasks";
import { launchView } from "../launch/launchView";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, cancelledError, configDto, deferred, instanceDto, resetRecorder, settle, startedStore, type Deferred } from "../test/launcher";
import { describeError } from "./errors";
import { resources } from "./resource";
import { sessionOf } from "./selectors";
import { isActiveTask } from "./tasks";
import { launchPromptCopy, type LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let instances: InstanceDto[];
let store: LauncherStore;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_720_000_000_000);
  resetRecorder(ipc);
  instances = [instanceDto("生存"), instanceDto("创造")];
  bootOverrides(ipc);
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

const MICROSOFT = accountDto({ account_type: "microsoft" });

/** 换一个状态容器重新首查：账户库为 accountList（当前账户是第一个），实例列表为 list。 */
async function restartWith(list: InstanceDto[], accountList: AccountDto[]): Promise<void> {
  store.stop();
  instances = list;
  bootOverrides(ipc, { accounts: accountList });
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
}

function renameOnDisk(from: string, to: string): void {
  ipc.overrides.set("rename_instance", () => {
    instances = instances.map((i) => (i.id === from ? { ...i, id: to } : i));
    return { id: to };
  });
}

/** 这个实例那条会话的会话 id；修复动作与结束游戏都凭它找那一局。 */
function sessionIdOf(id: string): string {
  const s = sessionOf(store.getState(), id);
  if (s === null) throw new Error(`「${id}」没有会话`);
  return s.taskId;
}

/** 新建实例装好时要写封面：实例设置按传入的原样存下。 */
function stubInstanceSettings(): void {
  const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
  ipc.overrides.set("get_instance_settings", () => settings);
  ipc.overrides.set("set_instance_settings", (args) => args.settings);
}

describe("改实例设置后按需重扫实例列表", () => {
  const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };

  it.each([
    ["隔离（换工作目录，存档数与 Mod 数跟着变）", { isolation: "enabled" as const }, 1],
    ["自定内存", { memoryMb: 4096 }, 1],
    ["简介", { description: "生存服" }, 1],
    ["封面", { cover: "grass" }, 1],
    ["JVM 参数（列表里没有它）", { jvmArgs: "-XX:+UseG1GC" }, 0],
    ["分辨率（列表里没有它）", { resolution: { width: 1280, height: 720 } }, 0],
  ])("%s", async (_name, patch, rescans) => {
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    const before = callsOf(ipc, "list_instances").length;
    await store.actions.updateInstanceSettings("生存", patch);
    expect(callsOf(ipc, "list_instances").length - before).toBe(rescans);
    expect(callsOf(ipc, "set_instance_settings")).toHaveLength(1);
  });
});

describe("同一实例的设置读改写按调用顺序串行", () => {
  const initial = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
  let disk: Record<string, Record<string, unknown>>;

  beforeEach(() => {
    disk = { 生存: { ...initial }, 创造: { ...initial } };
    ipc.overrides.set("get_instance_settings", (args) => ({ ...disk[String(args.id)] }));
    ipc.overrides.set("set_instance_settings", (args) => {
      disk[String(args.id)] = args.settings as Record<string, unknown>;
      return args.settings;
    });
  });

  it("连着改两项（全屏、JVM 参数）：两次都落盘，后一次不按改前读到的值把前一次冲掉", async () => {
    const [first, second] = await Promise.all([
      store.actions.updateInstanceSettings("生存", { fullscreen: true }),
      store.actions.updateInstanceSettings("生存", { jvmArgs: "-Xss2m" }),
    ]);
    expect(disk["生存"]).toMatchObject({ fullscreen: true, jvm_args: "-Xss2m" });
    expect(first).toMatchObject({ fullscreen: true, jvmArgs: "" });
    expect(second).toMatchObject({ fullscreen: true, jvmArgs: "-Xss2m" });
  });

  it("前一次写入失败不挡后面排着的那次，失败原样交给它自己的调用方", async () => {
    let failNext = true;
    ipc.overrides.set("set_instance_settings", (args) => {
      if (failNext) {
        failNext = false;
        throw new IpcError("invalid_argument", "分辨率不合法", { field: "resolution" });
      }
      disk[String(args.id)] = args.settings as Record<string, unknown>;
      return args.settings;
    });
    const results = await Promise.allSettled([
      store.actions.updateInstanceSettings("生存", { resolution: { width: 0, height: 0 } }),
      store.actions.updateInstanceSettings("生存", { memoryMb: 4096 }),
    ]);
    expect(results[0]).toMatchObject({ status: "rejected", reason: { code: "invalid_argument" } });
    expect(results[1].status).toBe("fulfilled");
    expect(disk["生存"]).toMatchObject({ memory_mb: 4096, resolution: { width: 854, height: 480 } });
  });

  it("不同实例之间不互相等：「创造」的写入不排在「生存」还没回来的那次后面", async () => {
    const held = deferred<unknown>();
    ipc.overrides.set("get_instance_settings", (args) => (args.id === "生存" ? held.promise : { ...disk[String(args.id)] }));
    const slow = store.actions.updateInstanceSettings("生存", { fullscreen: true });
    await store.actions.updateInstanceSettings("创造", { fullscreen: true });
    expect(disk["创造"]).toMatchObject({ fullscreen: true });
    held.resolve({ ...initial });
    await slow;
    expect(disk["生存"]).toMatchObject({ fullscreen: true });
  });
});

describe("固定 Java 引起的启动失败：修复动作改对固定的那一层", () => {
  beforeEach(() => {
    stubInstanceSettings();
  });

  it("全局固定的默认 Java 版本不够：通知的修复动作把默认 Java 改回自动选择再启动，不去动本来就是自动的实例设置", async () => {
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
    await store.actions.launch("生存");
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    expect(toast).toMatchObject({ title: "「生存」启动失败", body: "Java 17 无法运行 1.21.1", action: { label: "改回自动" } });
    const fix = store.actions.failureFix(sessionIdOf("生存"), "auto_default_java");
    if (!("run" in fix)) throw new Error("改回自动选择应是命令类修复动作");
    await fix.run();
    expect(callsOf(ipc, "update_config").filter((a) => "defaultJava" in a)).toEqual([{ defaultJava: "auto" }]);
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存", "生存"]);
  });

  it("实例自己固定的 Java 找不到：修复动作仍是把实例改回自动选择，不碰默认 Java", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("java_pinned_missing", "实例指定的 Java 不可用：D:/jdk/bin/java.exe（文件不存在）", { path: "D:/jdk/bin/java.exe", pinned_by: "instance" });
    });
    await store.actions.launch("生存");
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    expect(toast).toMatchObject({ body: "指定的 Java 不存在", action: { label: "改为自动" } });
    const fix = store.actions.failureFix(sessionIdOf("生存"), "auto_java");
    if (!("run" in fix)) throw new Error("改为自动选择应是命令类修复动作");
    await fix.run().catch(() => undefined);
    expect(callsOf(ipc, "set_instance_settings").map((a) => (a.settings as { java: string }).java)).toEqual(["auto"]);
    expect(callsOf(ipc, "update_config").filter((a) => "defaultJava" in a)).toEqual([]);
  });
});

describe("加载器自带的库缺失", () => {
  const MISSING = "加载器自带的库 forge-1.20.1-47.2.0-universal.jar 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器";
  const missing = () => new IpcError("loader_library_missing", MISSING, { path: "D:/mc/libraries/forge-1.20.1-47.2.0-universal.jar" });
  const repaired = { reinstalled: true, libraries: 3, assets: 0, natives: 0 };

  async function launchFails(): Promise<void> {
    instances = [instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.2.0" }] })];
    await store.actions.reload("instances");
    ipc.overrides.set("launch_game", () => {
      throw missing();
    });
    await store.actions.launch("生存");
  }

  function runnable(target: ReturnType<LauncherStore["actions"]["failureFix"]>): { run(): Promise<void> } {
    if (!("run" in target)) throw new Error("重新安装加载器应是命令类修复动作");
    return target;
  }

  it("启动失败：会话停在失败卡上，通知的动作是重新安装加载器，不是一条走不下去的报错", async () => {
    await launchFails();
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code: "loader_library_missing" } }]);
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    expect(toast).toMatchObject({ title: "「生存」启动失败", body: "加载器文件缺失", action: { label: "重新安装" } });
  });

  it("修复动作排一个补全任务，命令带上 reinstallLoader；装好后通知说清装的是加载器，并给启动入口", async () => {
    await launchFails();
    ipc.overrides.set("repair_instance", () => repaired);
    await runnable(store.actions.failureFix(sessionIdOf("生存"), "reinstall_loader")).run();
    expect(store.getState().tasks.find((t) => t.spec.command === "repair_instance")).toMatchObject({
      kind: "repair",
      title: "重新安装「生存」的加载器",
      detail: "1.20.1 · Forge 47.2.0",
      instanceId: "生存",
      spec: { args: { id: "生存", reinstallLoader: true } },
    });
    await settle();
    const [call] = callsOf(ipc, "repair_instance");
    expect(call).toMatchObject({ id: "生存", reinstallLoader: true });
    expect(call.taskId).toEqual(expect.any(String));
    const toast = store.getState().toasts.find((t) => t.tone === "success");
    expect(toast).toMatchObject({ title: "「生存」的加载器已重新安装", action: { label: "启动" } });
  });

  it("补好以后，补全前读取失败的资源包与 Mod 列表重读，别的实例不动", async () => {
    await launchFails();
    const reads: string[] = [];
    const stops = ["content:生存:packs", "mods:生存", "content:创造:packs"].map((key) =>
      resources.subscribe(
        key,
        async () => reads.push(key),
        () => undefined,
      ),
    );
    await settle();
    reads.length = 0;
    ipc.overrides.set("repair_instance", () => repaired);
    await runnable(store.actions.failureFix(sessionIdOf("生存"), "reinstall_loader")).run();
    await settle();
    for (const stop of stops) stop();
    expect(reads.sort()).toEqual(["content:生存:packs", "mods:生存"]);
  });

  it("重装失败：通知写任务标题与后端原文；重试仍是重装，不退回普通补全", async () => {
    await launchFails();
    const failing = () => {
      throw new IpcError("loader_version_not_found", "Forge 暂无适用于 1.20.1 的可用 loader 版本");
    };
    ipc.overrides.set("repair_instance", failing);
    await runnable(store.actions.failureFix(sessionIdOf("生存"), "reinstall_loader")).run();
    await settle();
    const task = store.getState().tasks.find((t) => t.spec.command === "repair_instance");
    if (task === undefined) throw new Error("应留下失败的重装任务");
    expect(task.status).toBe("failed");
    expect(store.getState().toasts.find((t) => t.title === "重新安装「生存」的加载器失败")).toMatchObject({ body: "Forge 暂无适用于 1.20.1 的可用 loader 版本", action: { label: "重试" } });

    ipc.overrides.set("repair_instance", () => repaired);
    store.actions.retryTask(task.id);
    await settle();
    expect(callsOf(ipc, "repair_instance").map((a) => a.reinstallLoader)).toEqual([true, true]);
  });

  it("游戏正在运行时不排重装：入口本该禁用，走到这里按编程错误抛出", async () => {
    instances = [instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.2.0" }] })];
    await store.actions.reload("instances");
    ipc.overrides.set("launch_game", () => deferred<unknown>().promise);
    void store.actions.launch("生存");
    await settle();
    await expect(store.actions.repairInstance("生存", { reinstallLoader: true })).rejects.toThrow("「生存」的游戏正在运行，先结束游戏");
    expect(store.getState().tasks.filter((t) => t.spec.command === "repair_instance")).toEqual([]);
  });

  it("普通补全的命令不带 reinstallLoader：任务标题与完成通知照旧", async () => {
    ipc.overrides.set("repair_instance", () => ({ ...repaired, reinstalled: false }));
    await store.actions.repairInstance("生存");
    await settle();
    expect(callsOf(ipc, "repair_instance").map((a) => "reinstallLoader" in a)).toEqual([false]);
    expect(store.getState().tasks[0]).toMatchObject({ title: "补全「生存」的游戏文件" });
    expect(store.getState().toasts.find((t) => t.tone === "success")).toMatchObject({ title: "「生存」已修复" });
  });
});

describe("修复完成后的启动失败卡", () => {
  beforeEach(() => {
    ipc.overrides.set("repair_instance", () => Promise.resolve({ reinstalled: false, libraries: 0, assets: 0, natives: 0 }));
  });

  const repairedToast = (id: string) => ["success", `「${id}」已修复`];
  const toasts = () => store.getState().toasts.map((t) => [t.tone, t.title]);

  const failLaunchWith = async (code: string, detail?: Record<string, unknown>) => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError(code, "启动失败", detail);
    });
    await store.actions.launch("生存");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code } }]);
  };
  const repair = async (id: string, opts?: { launchAfter?: boolean; reinstallLoader?: boolean }) => {
    await store.actions.repairInstance(id, opts);
    await settle();
  };

  it("版本文件不完整的失败卡随修复完成撤下：入口回到启动，通知说已修复", async () => {
    await failLaunchWith("version_broken");
    const fix = store.actions.failureFix(sessionIdOf("生存"), "repair");
    if (!("run" in fix)) throw new Error("修复实例应是命令类修复动作");
    await fix.run();
    await settle();
    expect(toasts()).toContainEqual(repairedToast("生存"));
    expect(store.getState().sessions).toEqual([]);
  });

  it("失败说的是加载器文件缺失：重装加载器后横幅收起", async () => {
    await failLaunchWith("loader_library_missing", { path: "D:/mc/libraries/fabric-loader-0.16.10.jar" });
    await repair("生存", { reinstallLoader: true });
    expect(store.getState().sessions).toEqual([]);
  });

  it("修复解决不了的失败卡留着：Java 不存在不会因为补全了文件就好", async () => {
    await failLaunchWith("java_missing", { major: 21, mc_version: "1.21.1" });
    await repair("生存");
    expect(toasts()).toContainEqual(repairedToast("生存"));
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code: "java_missing" } }]);
  });

  it("修复管不到的失败留着：网络问题修完文件还在", async () => {
    await failLaunchWith("files_offline", { count: 3 });
    await repair("生存");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code: "files_offline" } }]);
  });

  it("修的是别的实例时不动这张失败卡", async () => {
    await failLaunchWith("version_broken");
    await repair("创造");
    expect(toasts()).toContainEqual(repairedToast("创造"));
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);
  });

  it("修复本身失败：横幅留着，问题还在", async () => {
    await failLaunchWith("version_broken");
    ipc.overrides.set("repair_instance", () => {
      throw new IpcError("download_failed", "下载失败");
    });
    await repair("生存");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);
  });

  const unrepairable: [string, Partial<InstanceDto>, string][] = [
    [
      "后端说无法通过补全修复：报出的是后端给的原因",
      { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null },
      "缺少版本 JSON，且未记录原先安装的内容",
    ],
    ["整合包没导入完：报出的是重新导入那一句", { incomplete: { kind: "modpack", outcome: "pending", started_at: 1_719_999_000_000, spec: null, error: null } }, MODPACK_REIMPORT_COPY.note],
    [
      "整合包没导入完、版本 JSON 也不可用，后端报了它那句原因：照样报重新导入那一句",
      {
        status: "broken",
        broken_reason: { kind: "missing_json" },
        unrepairable: { kind: "modpack" },
        incomplete: { kind: "modpack", outcome: "pending", started_at: 1_719_999_000_000, spec: null, error: null },
        mc_version: null,
      },
      MODPACK_REIMPORT_COPY.note,
    ],
  ];
  it.each(unrepairable)("版本文件不完整的失败卡、重扫后实例已修不好（%s）：「修复实例」不排补全，按补全的标题报出原因", async (_name, over, reason) => {
    await failLaunchWith("version_broken");
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", over) : i));
    await store.actions.reload("instances");
    await settle();
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    const fromToast = toast === undefined ? undefined : toast.action;
    if (fromToast === undefined) throw new Error("启动失败通知应带修复动作");
    // 失败通知的动作与启动入口的「修复实例」是同一份映射，两条路都不排补全
    for (const fix of [store.actions.failureFix(sessionIdOf("生存"), "repair"), fromToast]) {
      if (!("run" in fix)) throw new Error("修复实例应是命令类修复动作");
      expect(fix.errorTitle).toBe(ACTION_ERROR.repair);
      const error = await Promise.resolve()
        .then(() => fix.run())
        .then(
          () => null,
          (e: unknown) => e,
        );
      expect(describeError(error)).toBe(reason);
    }
    await settle();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(store.getState().tasks).toEqual([]);
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code: "version_broken" } }]);
  });

  it("修好后接着启动却停在登录弹窗上：会话没被换掉，失败卡同样撤下", async () => {
    await failLaunchWith("version_broken");
    ipc.overrides.set("list_accounts", () => []);
    ipc.overrides.set("current_account", () => null);
    await store.actions.reload("accounts");
    await repair("生存", { launchAfter: true });
    expect(store.getState().login).toMatchObject({ kind: "no_account", intent: { kind: "launch", instanceId: "生存" } });
    expect(store.getState().sessions).toEqual([]);
  });
});

describe("启动拦截遇上补全修不好的实例：边角路径把原因交给错误处理", () => {
  const LOST = "缺少版本 JSON，且未记录原先安装的内容";
  const unrepairable: [string, Partial<InstanceDto>, string][] = [
    ["后端说无法通过补全修复：报出后端给的原因原文", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: null }, mc_version: null }, LOST],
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
      },
      "整合包导入未完成，补全无法补回缺失的 Mod 与配置。请删除此实例后重新导入。",
    ],
  ];

  /** 跑一遍修复动作：拒绝时返回拒绝的错误，成功时为 null。 */
  const outcomeOf = (run: () => void | Promise<void>) =>
    Promise.resolve()
      .then(run)
      .then(
        () => null,
        (e: unknown) => e,
      );

  /** 启动以缺文件失败（失败卡给的是重试），随后重扫出的「生存」换成 over：失败通知与启动入口上的重试动作。 */
  const failThenRescan = async (over: Partial<InstanceDto>) => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("files_offline", "还缺文件", { count: 3 });
    });
    await store.actions.launch("生存");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed", failure: { code: "files_offline" } }]);
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", over) : i));
    await store.actions.reload("instances");
    await settle();
    const toast = store.getState().toasts.find((t) => t.tone === "error");
    const fromToast = toast === undefined ? undefined : toast.action;
    if (fromToast === undefined) throw new Error("启动失败通知应带重试");
    return [store.actions.failureFix(sessionIdOf("生存"), "retry"), fromToast];
  };

  it.each(unrepairable)("失败通知上的「重试」点下去时实例已重扫成修不好（%s）：不排补全也不启动，按启动的标题报出原因", async (_name, over, reason) => {
    for (const fix of await failThenRescan(over)) {
      if (!("run" in fix)) throw new Error("重试应是命令类修复动作");
      expect(fix.errorTitle).toBe("「生存」启动失败");
      expect(describeError(await outcomeOf(fix.run))).toBe(reason);
    }
    await settle();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
    expect(store.getState().tasks).toEqual([]);
  });

  it("重试时实例已重扫成修得好的损坏：照旧转成修复并启动，排上补全", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    const [retry] = await failThenRescan({ status: "broken", broken_reason: { kind: "missing_json" } });
    if (!("run" in retry)) throw new Error("重试应是命令类修复动作");
    expect(await outcomeOf(retry.run)).toBeNull();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.title])).toEqual([["repair_instance", "补全「生存」的游戏文件"]]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
  });

  it.each(unrepairable)("补全完成后接着启动、重扫回来实例仍修不好（%s）：不再排补全也不启动，按启动失败的标题报出原因", async (_name, over, reason) => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }) : i));
    await store.actions.reload("instances");
    await settle();
    ipc.overrides.set("repair_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", over) : i));
      return { reinstalled: false, libraries: 0, assets: 0, natives: 0 };
    });
    // 修得好的损坏实例点启动：排上补全，完成后接着启动
    await store.actions.launch("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.status, t.title])).toEqual([["done", "补全「生存」的游戏文件"]]);
    // 补全本身已经完成，被拒的是接着的启动：标题说启动失败，不说补全后续设置没写入
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "「生存」启动失败", reason]]);
    expect(callsOf(ipc, "repair_instance")).toHaveLength(1);
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("补全完成后接着启动、后端以不是失败码的错误拒绝启动：按启动失败的标题报，落地照常收尾", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }) : i));
    await store.actions.reload("instances");
    await settle();
    ipc.overrides.set("repair_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存") : i));
      return { reinstalled: false, libraries: 0, assets: 0, natives: 0 };
    });
    const refused = new IpcError("instance_busy", "实例 生存 正在备份存档", { id: "生存", activity: "backing_up" });
    ipc.overrides.set("launch_game", () => {
      throw refused;
    });
    await store.actions.launch("生存");
    await settle();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存"]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", "「生存」启动失败", describeError(refused)]]);
    expect(store.getState().sessions).toEqual([]);
    const repaired = store.getState().instances.find((i) => i.id === "生存");
    if (repaired === undefined) throw new Error("补全后列表里没有「生存」");
    expect(launchView(store.getState(), repaired).kind).toBe("ready");
  });
});

describe("改名迁移启动会话", () => {
  it("启动失败的会话随改名换成新 id：重试按新名字启动，查看日志也落到新名字", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口");
    });
    await store.actions.launch("生存");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);

    renameOnDisk("生存", "生存二");
    expect(await store.actions.renameInstance("生存", "生存二")).toBe("生存二");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存二", phase: "failed" }]);

    expect(store.actions.failureFix(sessionIdOf("生存二"), "open_logs")).toEqual({ to: { page: "instance", id: "生存二", tab: "logs" } });
    const retry = store.actions.failureFix(sessionIdOf("生存二"), "retry");
    if (!("run" in retry)) throw new Error("重试应是命令类修复动作");
    ipc.overrides.set("launch_game", () => ({ pid: 4242 }));
    await retry.run();
    expect(callsOf(ipc, "launch_game").map((a) => a.versionId)).toEqual(["生存", "生存二"]);
  });

  it("失败卡让改的就是实例名：两个动作各带去头图改名与游戏设置，改名成功后失败卡撤下", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("path_unsupported", "路径含 Java 无法读取的字符", { char: "생", path: "D:/mc/versions/생존/생존.jar" });
    });
    await store.actions.launch("生存");
    const session = sessionIdOf("生存");
    expect(store.actions.failureFix(session, "rename_instance")).toEqual({ to: { page: "instance", id: "生存", tab: "overview", open: "rename" } });
    expect(store.actions.failureFix(session, "change_game_dir")).toEqual({ to: { page: "settings", section: "storage" } });

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().sessions).toEqual([]);
  });

  it("读不了的字符在游戏目录里：改了实例名照样启动不了，失败卡留着", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("path_unsupported", "路径含 Java 无法读取的字符", { char: "생", path: "D:/생존/versions/1.21/1.21.jar" });
    });
    await store.actions.launch("生存");
    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存二", phase: "failed", failure: { code: "path_unsupported" } }]);
  });

  it("同号确认里的实例也换成新 id；与改名无关的会话不动", async () => {
    await restartWith([instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })], [MICROSOFT]);
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await store.actions.launch("创造");
    await store.actions.launch("生存");
    const otherSessionId = sessionIdOf("创造");
    expect(store.getState().launchPrompt).toEqual({ instanceId: "生存", sharedWith: "创造", accountName: "Steve", quickPlay: null , skipPreLaunch: false });

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().launchPrompt).toEqual({ instanceId: "生存二", sharedWith: "创造", accountName: "Steve", quickPlay: null , skipPreLaunch: false });
    expect(store.getState().sessions).toMatchObject([{ taskId: otherSessionId, instanceId: "创造", phase: "running" }]);
    await settle();
  });
});

describe("启动准入与同号确认", () => {
  const AUTHLIB = accountDto({ account_type: "authlib_injector", auth_server: "Example Skin", server_url: "https://skin.example/api/yggdrasil/" });
  const shape = () => store.getState().sessions.map((s) => [s.instanceId, s.phase]);
  const launched = () => callsOf(ipc, "launch_game").map((a) => a.versionId);

  it("另一局在加载时点别的实例：抛出谁在启动，不建会话也不调 launch_game；那一局跑起来后照常启动", async () => {
    instances = [instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })];
    await store.actions.reload("instances");
    const loading = deferred<{ pid: number }>();
    ipc.overrides.set("launch_game", (args) => (args.versionId === "创造" ? loading.promise : { pid: 2 }));
    const first = store.actions.launch("创造");
    await settle();

    await expect(store.actions.launch("生存")).rejects.toThrow("「创造」正在启动，完成后才能启动其他实例");
    expect(shape()).toEqual([["创造", "preparing"]]);
    expect(launched()).toEqual(["创造"]);

    loading.resolve({ pid: 1 });
    await first;
    await store.actions.launch("生存");
    expect(shape()).toEqual([
      ["创造", "running"],
      ["生存", "running"],
    ]);
  });

  it("两个不隔离的实例：别的局在跑时抛出共用游戏目录与出路，不建会话也不调 launch_game", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await store.actions.launch("创造");
    await expect(store.actions.launch("生存")).rejects.toThrow("「创造」正在运行，与此实例共用游戏目录。请为其中一个实例开启隔离后再同时运行");
    expect(shape()).toEqual([["创造", "running"]]);
    expect(launched()).toEqual(["创造"]);
  });

  it("离线账户、别的局在跑且此实例隔离：不弹同号确认，直接再开一局，两局并存", async () => {
    instances = [instanceDto("生存", { isolated: true }), instanceDto("创造")];
    await store.actions.reload("instances");
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await store.actions.launch("创造");
    await store.actions.launch("生存");
    expect(store.getState().launchPrompt).toBeNull();
    expect(launched()).toEqual(["创造", "生存"]);
    expect(shape()).toEqual([
      ["创造", "running"],
      ["生存", "running"],
    ]);
  });

  it.each([
    ["微软", MICROSOFT],
    ["外置登录", AUTHLIB],
  ])("%s账户正被另一局用着：弹同号确认，取消什么都不启动，确认后照常再开一局；几局都用着时写最早开的那一局", async (_name, account) => {
    await restartWith(["生存", "创造", "空岛"].map((id) => instanceDto(id, { isolated: true })), [account]);
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await store.actions.launch("创造");
    expect(store.getState().launchPrompt).toBeNull();

    await store.actions.launch("生存");
    const prompt = store.getState().launchPrompt;
    expect(prompt).toEqual({ instanceId: "生存", sharedWith: "创造", accountName: "Steve", quickPlay: null, skipPreLaunch: false });
    if (prompt === null) throw new Error("应弹同号确认");
    const copy = launchPromptCopy(prompt);
    expect(copy).toMatchObject({ title: "用同一账户启动「生存」？", confirmLabel: "启动", tone: "primary" });
    expect(copy.body).toContain("「创造」正在使用账户 Steve");
    expect(launched()).toEqual(["创造"]);

    await store.actions.resolveLaunchPrompt(false);
    expect(store.getState().launchPrompt).toBeNull();
    expect(launched()).toEqual(["创造"]);
    expect(shape()).toEqual([["创造", "running"]]);

    await store.actions.launch("生存");
    await store.actions.resolveLaunchPrompt(true);
    expect(store.getState().launchPrompt).toBeNull();
    expect(launched()).toEqual(["创造", "生存"]);
    expect(store.getState().sessions.map((s) => [s.instanceId, s.phase, s.accountUuid])).toEqual([
      ["创造", "running", account.uuid],
      ["生存", "running", account.uuid],
    ]);

    await store.actions.launch("空岛");
    expect(store.getState().launchPrompt).toEqual({ instanceId: "空岛", sharedWith: "创造", accountName: "Steve", quickPlay: null , skipPreLaunch: false });
  });

  it("另一局用的是别的微软账户：不弹同号确认", async () => {
    const second = accountDto({ uuid: "00000000-0000-0000-0000-00000000a002", name: "Alex", account_type: "microsoft" });
    await restartWith([instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })], [MICROSOFT, second]);
    let current = MICROSOFT;
    ipc.overrides.set("current_account", () => current);
    ipc.overrides.set("set_current_account", (args) => {
      current = args.uuid === second.uuid ? second : MICROSOFT;
      return null;
    });
    ipc.overrides.set("launch_game", () => ({ pid: 1 }));
    await store.actions.launch("创造");
    await store.actions.selectAccount(second.uuid);
    await store.actions.launch("生存");
    expect(store.getState().launchPrompt).toBeNull();
    expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.accountUuid])).toEqual([
      ["创造", MICROSOFT.uuid],
      ["生存", second.uuid],
    ]);
  });

  describe("失败卡上的「以离线方式进单人」", () => {
    /** 「生存」以服务故障失败，接着「创造」用同一个微软账户启动、launch_game 的结局由 other 给；返回失败卡上的这个动作。 */
    const failThenLaunchOther = async (other: () => unknown) => {
      await restartWith([instanceDto("生存", { isolated: true }), instanceDto("创造", { isolated: true })], [MICROSOFT]);
      ipc.overrides.set("launch_game", (args) => {
        if (args.versionId === "创造") return other();
        if (args.offlineFallback !== true) throw new IpcError("account_service_down", "微软登录服务暂时不可用", { account: "Steve", status: 503 });
        return { pid: 3, offline: true };
      });
      await store.actions.launch("生存");
      const fix = store.actions.failureFix(sessionIdOf("生存"), "launch_offline_once");
      if (!("run" in fix)) throw new Error("以离线方式进单人应是命令类修复动作");
      void store.actions.launch("创造");
      await settle();
      return fix;
    };

    it("别的局只是在跑（同一账户、不共用工作目录）：照常启动，不弹同号确认，两局并存", async () => {
      const fix = await failThenLaunchOther(() => ({ pid: 2 }));
      expect(shape()).toEqual([
        ["生存", "failed"],
        ["创造", "running"],
      ]);
      await fix.run();
      expect(store.getState().launchPrompt).toBeNull();
      expect(callsOf(ipc, "launch_game").map((a) => [a.versionId, a.offlineFallback])).toEqual([
        ["生存", false],
        ["创造", false],
        ["生存", true],
      ]);
      expect(shape()).toEqual([
        ["创造", "running"],
        ["生存", "running"],
      ]);
    });

    it("别的局正在加载：抛出谁在启动，不发起启动，失败卡留着", async () => {
      const loading = deferred<{ pid: number }>();
      const fix = await failThenLaunchOther(() => loading.promise);
      await expect(fix.run()).rejects.toThrow("「创造」正在启动，完成后才能启动其他实例");
      expect(callsOf(ipc, "launch_game")).toHaveLength(2);
      expect(shape()).toEqual([
        ["生存", "failed"],
        ["创造", "preparing"],
      ]);
      loading.resolve({ pid: 2 });
      await settle();
    });
  });

  describe("补全完成后接着启动", () => {
    const REPAIRED = { reinstalled: false, libraries: 0, assets: 0, natives: 0 };

    it("别的局正在加载：不启动，只发带「启动」的已修复通知", async () => {
      instances = [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }), instanceDto("创造", { isolated: true })];
      await store.actions.reload("instances");
      const repair = deferred<void>();
      ipc.overrides.set("repair_instance", async () => {
        await repair.promise;
        instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存") : i));
        return REPAIRED;
      });
      const loading = deferred<{ pid: number }>();
      ipc.overrides.set("launch_game", () => loading.promise);
      // 修得好的损坏实例点启动：排上补全，完成后接着启动
      await store.actions.launch("生存");
      await settle();
      void store.actions.launch("创造");
      await settle();
      expect(shape()).toEqual([["创造", "preparing"]]);

      repair.resolve();
      await settle();
      expect(store.getState().tasks.map((t) => [t.status, t.title])).toEqual([["done", "补全「生存」的游戏文件"]]);
      expect(launched()).toEqual(["创造"]);
      expect(store.getState().toasts.filter((t) => t.tone === "success")).toMatchObject([{ title: "「生存」已修复", action: { label: "启动" } }]);
      loading.resolve({ pid: 1 });
      await settle();
    });

    it("别的局只是在跑、此实例隔离：照常接着启动，两局并存", async () => {
      instances = [instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, isolated: true }), instanceDto("创造")];
      await store.actions.reload("instances");
      ipc.overrides.set("launch_game", () => ({ pid: 1 }));
      await store.actions.launch("创造");
      ipc.overrides.set("repair_instance", () => {
        instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { isolated: true }) : i));
        return REPAIRED;
      });
      await store.actions.launch("生存");
      await settle();
      expect(launched()).toEqual(["创造", "生存"]);
      expect(shape()).toEqual([
        ["创造", "running"],
        ["生存", "running"],
      ]);
    });
  });
});

describe("游玩记录没跟上时改名、删除照成功处理", () => {
  const lagged = (message: string, detail: Record<string, unknown>) => new IpcError("play_records_failed", message, { ...detail, causes: ["拒绝访问。 (os error 5)"] });

  it("改名：按 detail.renamed_to 迁移界面上挂在旧 id 上的状态，再提示记录之后补上", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口");
    });
    await store.actions.launch("生存");
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
      throw lagged("实例已重命名为「生存二」，但游玩记录未能同步更新：拒绝访问。 (os error 5)", { id: "生存", renamed_to: "生存二" });
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(await store.actions.renameInstance("生存", "生存二")).toBe("生存二");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存二", phase: "failed" }]);
    expect(store.getState().instances.map((i) => i.id).sort()).toEqual(["创造", "生存二"]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["warning", "「生存二」的游玩记录未能同步更新", "后续将自动补全"]);
    expect(warn.mock.calls[0][0]).toBe("实例已重命名为「生存二」，但游玩记录未能同步更新：拒绝访问。 (os error 5)");
  });

  it("改名报别的错照常抛出，界面状态不迁移；报这个码却缺 renamed_to 是契约被破坏", async () => {
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口");
    });
    await store.actions.launch("生存");
    ipc.overrides.set("rename_instance", () => {
      throw new IpcError("instance_busy", "「生存」正在补全文件", { id: "生存", activity: "installing" });
    });
    await expect(store.actions.renameInstance("生存", "生存二")).rejects.toMatchObject({ code: "instance_busy" });
    ipc.overrides.set("rename_instance", () => {
      throw lagged("实例已重命名为「生存二」，但游玩记录未能同步更新：拒绝访问。 (os error 5)", { id: "生存" });
    });
    await expect(store.actions.renameInstance("生存", "生存二")).rejects.toThrow("改名报 play_records_failed 却没给出 detail.renamed_to");
    expect(store.getState().sessions).toMatchObject([{ instanceId: "生存", phase: "failed" }]);
    expect(store.getState().toasts.map((t) => t.title)).not.toContain("「生存二」的游玩记录未能同步更新");
  });

  it("删除：照删除成功清理并通知，另提示记录之后补上", async () => {
    ipc.overrides.set("delete_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      throw lagged("实例已删除，但游玩记录未能同步更新：拒绝访问。 (os error 5)", { id: "生存" });
    });
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await store.actions.deleteInstance("生存", 2);
    expect(store.getState().instances.map((i) => i.id)).toEqual(["创造"]);
    expect(store.getState().toasts.map((t) => [t.tone, t.title, t.body])).toEqual(
      expect.arrayContaining([
        ["info", "已删除「生存」", "2 个存档已移至回收站"],
        ["warning", "「生存」的游玩记录未能同步更新", "后续将自动补全"],
      ]),
    );
  });

  it("删除报别的错照常抛出，不弹「已删除」", async () => {
    ipc.overrides.set("delete_instance", () => {
      throw new IpcError("io", "拒绝访问");
    });
    await expect(store.actions.deleteInstance("生存", 0)).rejects.toMatchObject({ code: "io" });
    expect(store.getState().toasts.map((t) => t.title)).not.toContain("已删除「生存」");
  });
});

describe("切换游戏目录", () => {
  it("按实例划分的数据、游玩统计与多人游戏列表都重取，与游戏目录无关的不动", async () => {
    const fetched: string[] = [];
    const watch = (key: string) => resources.subscribe(key, async () => fetched.push(key), () => undefined);
    const keys = ["mods:生存", "content:生存", "settings:生存", "history:生存:checks", "play-stats:2024-07-01:2024-07-31", "installed-sources:[\"创造\",\"生存\"]", "match:modrinth:AANobbMI:mod:auto", "servers:known", "servers:pinned", "news"];
    const stops = keys.map(watch);
    await settle();
    expect(fetched.sort()).toEqual([...keys].sort());
    fetched.length = 0;
    ipc.overrides.set("set_game_directory", () => null);
    await store.actions.setGameDirectory("D:/Other/.minecraft");
    await settle();
    expect(fetched.sort()).toEqual(keys.filter((k) => k !== "servers:pinned" && k !== "news").sort());
    for (const stop of stops) stop();
  });
});

describe("侧栏固定的读改写按调用顺序串行", () => {
  let stored: string[];
  let failNextWrite: boolean;

  beforeEach(() => {
    stored = [];
    failNextWrite = false;
    ipc.overrides.set("set_sidebar_pins", (args) => {
      if (failNextWrite) {
        failNextWrite = false;
        throw new IpcError("config_write_failed", "配置写入失败");
      }
      stored = [...(args.pins as string[])];
      return stored;
    });
  });

  it("快速连续固定两个实例：两个都在，顺序与点击顺序一致", async () => {
    await Promise.all([store.actions.togglePin("生存"), store.actions.togglePin("创造")]);
    expect(stored).toEqual(["生存", "创造"]);
    expect(store.getState().sidebarPins).toEqual(["生存", "创造"]);
    expect(callsOf(ipc, "set_sidebar_pins").map((a) => a.pins)).toEqual([["生存"], ["生存", "创造"]]);
  });

  it("新建的实例装好时自动固定，同时取消固定另一个：两次改动都留下", async () => {
    await store.actions.togglePin("生存");
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    stubInstanceSettings();
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" });
    await settle();
    // 写入按到达顺序挂起，逐个放行：取消固定还没写完时，装好的实例落地要写固定
    const held: (() => void)[] = [];
    ipc.overrides.set(
      "set_sidebar_pins",
      (args) =>
        new Promise<string[]>((resolve) =>
          held.push(() => {
            stored = [...(args.pins as string[])];
            resolve(stored);
          }),
        ),
    );
    const unpin = store.actions.togglePin("生存");
    instances = [...instances, instanceDto("新世界")];
    install.resolve({ id: "新世界" });
    await settle();
    while (held.length > 0) {
      const release = held.shift();
      if (release === undefined) throw new Error("没有挂起的写入");
      release();
      await settle();
    }
    await unpin;
    expect(stored).toEqual(["新世界"]);
    expect(store.getState().sidebarPins).toEqual(["新世界"]);
  });

  it("前一次写入失败：错误交给它的调用方，后一次照常在原列表上执行", async () => {
    failNextWrite = true;
    const results = await Promise.allSettled([store.actions.togglePin("生存"), store.actions.togglePin("创造")]);
    expect(results[0]).toMatchObject({ status: "rejected", reason: { code: "config_write_failed" } });
    expect(results[1]).toEqual({ status: "fulfilled", value: undefined });
    expect(stored).toEqual(["创造"]);
  });
});

describe("改名、删除后挂在原 id 上的按需数据与游玩统计失效", () => {
  const perInstance = [
    "mods:生存",
    "content:生存",
    "settings:生存",
    "history:生存",
    "history:生存:checks",
    "crash:生存",
    "log:生存",
    "mod-updates:生存",
    "plan:生存:modrinth:AANobbMI:v2",
    "memory-advice:生存",
  ];
  const stats = "play-stats:2024-07-01:2024-07-31";

  /** 先订阅再退订：条目留在缓存里没人订阅，之后有人按同一个 key 订阅时直接拿到它。 */
  async function cacheIdle(keys: readonly string[]): Promise<void> {
    const stops = keys.map((key) => resources.subscribe(key, async () => `「生存」改名或删除前的 ${key}`, () => undefined));
    await settle();
    for (const stop of stops) stop();
  }

  function watchStats(): { fetches: () => number; stop: () => void } {
    let fetches = 0;
    const stop = resources.subscribe(
      stats,
      async () => {
        fetches += 1;
        return fetches;
      },
      () => undefined,
    );
    return { fetches: () => fetches, stop };
  }

  const statuses = () => perInstance.map((key) => resources.snapshot(key).status);
  const allLoading = perInstance.map(() => "loading");

  it("改名后新建同名实例：装好时丢掉原 id 下留着的缓存，新实例页不会读到改名前那个实例的 Mod、设置、日志与安装计划", async () => {
    await cacheIdle(perInstance);
    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(statuses()).toEqual(perInstance.map(() => "ready"));

    ipc.overrides.set("install_version", () => {
      instances = [...instances, instanceDto("生存")];
      return { id: "生存" };
    });
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
    await store.actions.createInstance({ name: "生存", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" });
    await settle();

    expect(store.getState().toasts.map((t) => t.title)).toContain("「生存」已安装完成");
    expect(statuses()).toEqual(allLoading);
  });

  it("把别的实例改成曾经用过的名字：同样丢掉这个名字下留着的缓存", async () => {
    await cacheIdle(perInstance);
    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    renameOnDisk("创造", "生存");
    await store.actions.renameInstance("创造", "生存");
    expect(statuses()).toEqual(allLoading);
  });

  it("改名：游玩统计按迁移到新名字下的记录重取，日历不把改了名的实例说成已删除", async () => {
    const watched = watchStats();
    await settle();
    expect(watched.fetches()).toBe(1);
    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    await settle();
    expect(watched.fetches()).toBe(2);
    watched.stop();
  });

  it("删除：同名新实例的安装计划与内存建议也从头取；游玩统计去掉已清掉的记录", async () => {
    await cacheIdle(perInstance);
    const watched = watchStats();
    await settle();
    ipc.overrides.set("delete_instance", () => {
      instances = instances.filter((i) => i.id !== "生存");
      return { existed: true };
    });

    await store.actions.deleteInstance("生存", 0);
    await settle();

    expect(statuses()).toEqual(allLoading);
    expect(watched.fetches()).toBe(2);
    watched.stop();
  });
});

describe("改名迁移任务", () => {
  it("失败的任务重试时按新名字调用命令，落地通知写新名字；下载中的 Java 装好后固定给新名字", async () => {
    let fail = true;
    ipc.overrides.set("install_resource", () => {
      if (fail) throw new IpcError("download_failed", "下载源暂时不可用");
      return { resource_type: "shader", world: null, file_name: "bsl.zip", replaced: [], active: false };
    });
    await store.actions.installResource({
      resourceType: "shader",
      platform: "modrinth",
      projectId: "bsl",
      name: "BSL",
      targets: [{ instanceId: "生存", fileVersionId: "b1", world: null, optional: [] }],
    });
    const java = deferred<unknown>();
    ipc.overrides.set("install_java", () => java.promise);
    await store.actions.installJava(21, { pinFor: "生存" });
    await settle();
    const [failed] = store.getState().tasks;
    expect(failed.status).toBe("failed");

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().tasks[0]).toMatchObject({ instanceId: "生存二", spec: { args: { versionId: "生存二" } } });

    fail = false;
    store.actions.retryTask(failed.id);
    await settle();
    expect(callsOf(ipc, "install_resource").map((a) => a.versionId)).toEqual(["生存", "生存二"]);
    expect(store.getState().toasts.map((t) => t.body)).toContain("已放入「生存二」，请进入游戏后在光影列表中选择");

    const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    java.resolve({ component: "java-runtime-delta", version: { major: 21, minor: 0, security: 5, patch: 0, build: 11, raw: "21.0.5" }, java_executable: "C:/jdk21/bin/java.exe" });
    await settle();
    expect(callsOf(ipc, "set_instance_settings").map((a) => a.id)).toEqual(["生存二"]);
  });

  it.each([
    ["备份存档", "world_backup", "backup_world", { id: "生存", world: "w1" }, { id: "生存二" }],
    ["导出存档", "world_backup", "export_world", { id: "生存", world: "w1", dest: "D:\\导出\\w1.zip" }, { id: "生存二" }],
    ["导出存档备份", "world_backup", "export_world_backup_archive", { source: { scope: "instance", id: "生存" }, world: "w1", file: "1720-manual.zip", destination: "D:\\导出\\w1.zip" }, { source: { scope: "instance", id: "生存二" } }],
    ["恢复存档", "world_restore", "restore_world_backup", { id: "生存", world: "w1", file: "1720-manual.zip" }, { id: "生存二" }],
    ["导出整合包", "modpack_export", "export_modpack", { id: "生存", options: { destination: "D:\\包.mrpack", name: "包", version: "1.0.0", summary: null, extras: [], include_disabled: false } }, { id: "生存二" }],
    ["更新一个 Mod", "mod", "update_mod", { versionId: "生存", fileName: "a.jar", modVersionId: "v2" }, { versionId: "生存二" }],
    ["开局 Mod", "mod", "install_mods", { versionId: "生存", platform: "modrinth", projectId: "p", starter: true, items: [{ platform: "modrinth", projectId: "p", modVersionId: "v", title: "P", fileSize: null }] }, { versionId: "生存二" }],
    ["批量更新", "mod", "update_mods", { versionId: "生存", items: [{ fileName: "a.jar", platform: "modrinth", projectId: "p", modVersionId: "v", title: "P", fileSize: null }] }, { versionId: "生存二" }],
  ] as const)("重启后恢复的%s：改名后任务与命令参数都指向新名字", async (_name, kind, command, args, renamed) => {
    store.stop();
    resetRecorder(ipc);
    const record: TaskRecordDto = {
      id: "task-old",
      kind,
      title: "上次的任务",
      detail: "",
      instance_id: "生存",
      status: "failed",
      progress: 0,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: { code: "interrupted", message: "关闭时中断" },
      created_at: 1_719_000_000_000,
      finished_at: 1_719_000_000_500,
      game_dir: "D:/Games/.minecraft",
      spec: { command, args },
    };
    bootOverrides(ipc, { journal: [record] });
    ipc.overrides.set("list_instances", () => instances);
    renameOnDisk("生存", "生存二");
    store = await startedStore();
    await store.actions.renameInstance("生存", "生存二");
    const [task] = store.getState().tasks;
    expect(task.instanceId).toBe("生存二");
    expect(task.spec.args).toEqual({ ...args, ...renamed });
  });

  it("从别的实例找回存档失败后来源实例改名：重试按来源的新名字找备份，恢复到的实例不变；来源是别处的不动", async () => {
    let fail = true;
    ipc.overrides.set("restore_world_backup", () => {
      if (fail) throw new IpcError("io_failed", "磁盘暂时不可用");
      return { world: "w1", previous_in_recycle_bin: false };
    });
    // 备份文件夹名的大小写可能与实例不同
    instances = [instanceDto("Survival"), instanceDto("创造")];
    await store.actions.reload("instances");
    await store.actions.recoverWorld("创造", { scope: "instance", id: "survival" }, "w1", "旧世界", "1720-manual.zip");
    await store.actions.recoverWorld("创造", { scope: "instance", id: "已删除的实例" }, "w2", "旧世界", "1720-manual.zip");
    await store.actions.recoverWorld("创造", { scope: "shared" }, "w3", "旧世界", "1720-manual.zip");
    await settle();
    const failed = store.getState().tasks;
    expect(failed.map((t) => t.status)).toEqual(["failed", "failed", "failed"]);

    renameOnDisk("Survival", "生存二");
    await store.actions.renameInstance("Survival", "生存二");
    fail = false;
    resetRecorder(ipc);
    for (const task of failed) store.actions.retryTask(task.id);
    await settle();
    expect(callsOf(ipc, "restore_world_backup").map((a) => [a.id, a.world, a.source])).toEqual([
      ["创造", "w1", { scope: "instance", id: "生存二" }],
      ["创造", "w2", { scope: "instance", id: "已删除的实例" }],
      ["创造", "w3", { scope: "shared" }],
    ]);
  });

  it.each([
    ["新建", (name: string) => TASK_TEXT.createDetail(name)],
    ["装 Mod 带前置", (name: string) => TASK_TEXT.installDetail(name, 2)],
    ["装资源", (name: string) => TASK_TEXT.installDetail(name, 0)],
    ["更新一个 Mod", (name: string) => TASK_TEXT.updateDetail("1.0", "2.0", name)],
    ["批量更新", (name: string) => TASK_TEXT.updateAllDetail(name)],
    ["开局 Mod", (name: string) => TASK_TEXT.starterDetail(name)],
    ["存档任务", (name: string) => TASK_TEXT.backupDetail(name)],
    ["导出整合包", (name: string) => TASK_TEXT.exportDetail("1.0.0", name)],
  ])("%s的详情：任务行与写回的任务日志都换成新名字，别的字样原样", async (_name, detail) => {
    store.stop();
    resetRecorder(ipc);
    const record: TaskRecordDto = {
      id: "task-old",
      kind: "mod",
      title: "上次的任务",
      detail: detail("生存"),
      instance_id: "生存",
      status: "failed",
      progress: 0,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: { code: "interrupted", message: "关闭时中断" },
      created_at: 1_719_000_000_000,
      finished_at: 1_719_000_000_500,
      game_dir: "D:/Games/.minecraft",
      spec: { command: "update_mods", args: { versionId: "生存", items: [] } },
    };
    bootOverrides(ipc, { journal: [record] });
    ipc.overrides.set("list_instances", () => instances);
    renameOnDisk("生存", "生存二");
    store = await startedStore();
    await store.actions.renameInstance("生存", "生存二");

    expect(store.getState().tasks[0].detail).toBe(detail("生存二"));
    await store.actions.flushTaskJournal();
    const saved = callsOf(ipc, "save_task_journal").at(-1)?.tasks as TaskRecordDto[];
    expect(saved[0].detail).toBe(detail("生存二"));
  });

  it("真实入队的任务：详情写新名字，版本号与前置数不动；别的实例的任务不动", async () => {
    ipc.overrides.set("install_resource", () => {
      throw new IpcError("download_failed", "下载源暂时不可用");
    });
    const failShader = (instanceId: string) =>
      store.actions.installResource({ resourceType: "shader", platform: "modrinth", projectId: "bsl", name: "BSL", targets: [{ instanceId, fileVersionId: "b1", world: null, optional: [] }] });
    await failShader("生存");
    await failShader("创造");
    await settle();

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");

    expect(store.getState().tasks.map((t) => [t.instanceId, t.title, t.detail])).toEqual([
      ["生存二", "安装 BSL", "到「生存二」"],
      ["创造", "安装 BSL", "到「创造」"],
    ]);
  });

  it("新名字里的 $ 照字面写进详情，不当替换占位符", async () => {
    await store.actions.backupWorld("生存", "w1", "旧世界");
    await settle();
    renameOnDisk("生存", "生存$&二");
    await store.actions.renameInstance("生存", "生存$&二");
    expect(store.getState().tasks[0].detail).toBe("「生存$&二」");
  });

  it("存档与实例同名：备份任务的标题说的是存档，不跟着改；详情说的是实例，改", async () => {
    await store.actions.backupWorld("生存", "生存", "生存");
    await settle();
    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().tasks[0]).toMatchObject({ title: "备份「生存」", detail: "「生存二」" });
  });

  it("只靠主类探测到加载器、读不出版本号的实例：补全照常排上，详情只写加载器名", async () => {
    instances = instances.map((i) => (i.id === "生存" ? { ...i, loaders: [{ kind: "fabric", version: null }] } : i));
    await store.actions.reload("instances");
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    expect(store.getState().tasks[0]).toMatchObject({ kind: "repair", detail: "1.21.1 · Fabric" });
  });

  it("补全任务的标题写的是实例：跟着换成新名字，详情里的版本不动", async () => {
    ipc.overrides.set("repair_instance", () => {
      throw new IpcError("download_failed", "下载源暂时不可用");
    });
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks[0]).toMatchObject({ status: "failed", title: "补全「生存」的游戏文件", detail: "1.21.1" });

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().tasks[0]).toMatchObject({ title: "补全「生存二」的游戏文件", detail: "1.21.1" });
  });

  it("重新安装加载器的任务改名后标题还是重新安装加载器，不变成补全", async () => {
    ipc.overrides.set("repair_instance", () => {
      throw new IpcError("download_failed", "下载源暂时不可用");
    });
    await store.actions.repairInstance("生存", { reinstallLoader: true });
    await settle();
    expect(store.getState().tasks[0]).toMatchObject({ status: "failed", title: "重新安装「生存」的加载器" });

    renameOnDisk("生存", "生存二");
    await store.actions.renameInstance("生存", "生存二");
    expect(store.getState().tasks[0]).toMatchObject({ title: "重新安装「生存二」的加载器", spec: { args: { id: "生存二", reinstallLoader: true } } });
  });

  it("失败的导入留下的半成品改了名：重试跟到新名字，不在旧名字下再导入一份，占位与入队上下文也跟过去", async () => {
    ipc.overrides.set("install_modpack", () => {
      throw new IpcError("network_failed", "连接超时");
    });
    await store.actions.installModpack({
      source: { kind: "local", path: "D:/包.mrpack" },
      name: "整合包",
      packName: "樱落",
      packVersion: "1.0.0",
      modCount: 3,
      cover: null,
      excludedOptional: [],
      mcVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.5",
    } as never);
    const incomplete: InstanceDto["incomplete"] = { kind: "modpack", outcome: "failed", started_at: 1_720_000_000_000, spec: null, error: { code: "network_failed", message: "连接超时" } };
    instances = [...instances, instanceDto("整合包", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, incomplete })];
    await settle();
    const [failed] = store.getState().tasks;
    expect(failed.status).toBe("failed");

    renameOnDisk("整合包", "周末包");
    await store.actions.renameInstance("整合包", "周末包");
    expect(store.getState().tasks[0]).toMatchObject({ instanceId: "周末包", spec: { args: { name: "周末包" } } });

    store.actions.retryTask(failed.id);
    await settle();
    expect(callsOf(ipc, "install_modpack").map((a) => a.name)).toEqual(["整合包", "周末包"]);
  });

  it("失败的新建留下的半成品改了名：重试按新名字补全，不在旧名字下再装一份", async () => {
    stubInstanceSettings();
    ipc.overrides.set("install_version", () => {
      throw new IpcError("network_failed", "连接超时");
    });
    const incomplete: InstanceDto["incomplete"] = { kind: "install", outcome: "failed", started_at: 1_720_000_000_000, spec: { mc_version: "1.21.1", loader: null, loader_version: null, optifine: null }, error: { code: "network_failed", message: "连接超时" } };
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "c1" });
    instances = [...instances, instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, incomplete })];
    await settle();
    const [failed] = store.getState().tasks;
    expect(failed.status).toBe("failed");

    renameOnDisk("新世界", "老世界");
    await store.actions.renameInstance("新世界", "老世界");
    ipc.overrides.set("repair_instance", () => ({ reinstalled: true, libraries: 1, assets: 0, natives: 0 }));
    store.actions.retryTask(failed.id);
    await settle();
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["老世界"]);
    expect(callsOf(ipc, "install_version")).toHaveLength(1);
  });

  it("等登录的启动跟到新名字：改名在弹窗打开时落盘，登录后启动新名字", async () => {
    ipc.overrides.set("list_accounts", () => []);
    ipc.overrides.set("current_account", () => null);
    await store.actions.reload("accounts");
    const renaming = deferred<{ id: string }>();
    ipc.overrides.set("rename_instance", () => renaming.promise);
    const done = store.actions.renameInstance("生存", "生存二");
    await store.actions.launch("生存");
    expect(store.getState().login).toMatchObject({ kind: "no_account", intent: { kind: "launch", instanceId: "生存" } });

    instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
    renaming.resolve({ id: "生存二" });
    await done;
    expect(store.getState().login).toMatchObject({ kind: "no_account", intent: { kind: "launch", instanceId: "生存二", quickPlay: null } });
  });
});

describe("改名已落盘、之后的读取失败：内存里挂在旧 id 上的引用照样迁到新名字", () => {
  /**
   * 生存：固定在侧栏、是当前实例；有一个启动失败的会话、一个失败的光影任务，还有一个装好后要固定给它的 Java。
   * 后端改名时连带改侧栏固定与当前实例（返回改名用的 rename_instance 改写）。
   */
  async function seedReferences(): Promise<{ java: Deferred<unknown>; failedTaskId: string; renameOnBackend: () => void }> {
    let pins: string[] = [];
    let selected: string | null = null;
    ipc.overrides.set("set_sidebar_pins", (args) => (pins = args.pins as string[]));
    ipc.overrides.set("get_sidebar_pins", () => pins);
    ipc.overrides.set("update_config", (args) => {
      if ("selectedVersion" in args) selected = args.selectedVersion as string | null;
      return null;
    });
    ipc.overrides.set("get_config", () => configDto({ selected_version: selected }));
    await store.actions.togglePin("生存");
    await store.actions.selectInstance("生存");
    ipc.overrides.set("launch_game", () => {
      throw new IpcError("version_broken", "找不到启动入口");
    });
    await store.actions.launch("生存");
    ipc.overrides.set("install_resource", () => {
      throw new IpcError("download_failed", "下载源暂时不可用");
    });
    await store.actions.installResource({
      resourceType: "shader",
      platform: "modrinth",
      projectId: "bsl",
      name: "BSL",
      targets: [{ instanceId: "生存", fileVersionId: "b1", world: null, optional: [] }],
    });
    const java = deferred<unknown>();
    ipc.overrides.set("install_java", () => java.promise);
    await store.actions.installJava(21, { pinFor: "生存" });
    await settle();
    const failed = store.getState().tasks.find((t) => t.status === "failed");
    if (failed === undefined) throw new Error("光影任务应已失败");
    const renameOnBackend = () =>
      ipc.overrides.set("rename_instance", () => {
        instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
        pins = pins.map((p) => (p === "生存" ? "生存二" : p));
        if (selected === "生存") selected = "生存二";
        return { id: "生存二" };
      });
    return { java, failedTaskId: failed.id, renameOnBackend };
  }

  it.each([
    ["实例列表", "list_instances"],
    ["侧栏固定", "get_sidebar_pins"],
    ["全局设置", "get_config"],
  ])("%s无法读取：会话、任务、入队上下文、固定、当前实例与 lastRename 都迁过去；改名照成功返回，读取失败单独提示", async (_name, command) => {
    const { java, failedTaskId, renameOnBackend } = await seedReferences();
    expect(store.getState()).toMatchObject({ sidebarPins: ["生存"], selectedInstanceId: "生存" });
    renameOnBackend();
    ipc.overrides.set(command, () => {
      throw new IpcError("io_error", "读取失败：拒绝访问。 (os error 5)");
    });
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const frames: string[][] = [];
    const off = store.subscribe(() => {
      const s = store.getState();
      if (s.lastRename !== null) frames.push(s.instances.map((i) => i.id));
    });

    expect(await store.actions.renameInstance("生存", "生存二")).toBe("生存二");
    off();

    const state = store.getState();
    expect(state.lastRename).toMatchObject({ from: "生存", to: "生存二" });
    expect(state.instances.map((i) => i.id)).toEqual(["生存二", "创造"]);
    // 外壳按 lastRename 改写历史、按实例列表剪路由：两者必须同一帧到达，不能有一帧新名字还不在列表里
    expect(frames.length).toBeGreaterThan(0);
    for (const ids of frames) expect(ids).toContain("生存二");
    expect(state.sidebarPins).toEqual(["生存二"]);
    expect(state.selectedInstanceId).toBe("生存二");
    expect(state.sessions).toMatchObject([{ instanceId: "生存二", phase: "failed" }]);
    expect(state.tasks.find((t) => t.id === failedTaskId)).toMatchObject({ instanceId: "生存二", spec: { args: { versionId: "生存二" } } });
    expect(state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["error", "无法刷新实例列表", "读取失败：拒绝访问。 (os error 5)"]);
    expect(error).toHaveBeenCalledWith("无法刷新实例列表", expect.objectContaining({ code: "io_error" }));

    const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    java.resolve({ component: "java-runtime-delta", version: { major: 21, minor: 0, security: 5, patch: 0, build: 11, raw: "21.0.5" }, java_executable: "C:/jdk21/bin/java.exe" });
    await settle();
    expect(callsOf(ipc, "set_instance_settings").map((a) => a.id)).toEqual(["生存二"]);
  });

  it("改名前已在路上的重扫与固定读取在改名之后、改名的重扫之前回来：列表与固定仍是新名字，不退回旧 id", async () => {
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    await store.actions.togglePin("生存");
    const staleScan = deferred<InstanceDto[]>();
    const stalePins = deferred<string[]>();
    ipc.overrides.set("list_instances", () => staleScan.promise);
    ipc.overrides.set("get_sidebar_pins", () => stalePins.promise);
    void store.actions.refreshInstances();
    void store.actions.reload("pins");
    await settle();

    const renameScan = deferred<InstanceDto[]>();
    ipc.overrides.set("rename_instance", () => ({ id: "生存二" }));
    ipc.overrides.set("list_instances", () => renameScan.promise);
    ipc.overrides.set("get_sidebar_pins", () => ["生存二"]);
    const renamed = store.actions.renameInstance("生存", "生存二");
    await settle();
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存二", "创造"]);

    staleScan.resolve([instanceDto("生存"), instanceDto("创造")]);
    stalePins.resolve(["生存"]);
    await settle();
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存二", "创造"]);
    expect(store.getState().sidebarPins).toEqual(["生存二"]);

    renameScan.resolve([instanceDto("生存二"), instanceDto("创造"), instanceDto("新世界")]);
    expect(await renamed).toBe("生存二");
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存二", "创造", "新世界"]);
  });

  it("手里的固定列表还留着与新名字同名的旧实例：就地迁移时去掉它，不出现两项新名字；之后固定别的实例照常写成", async () => {
    // 固定列表读到的时候「生存二」还在，之后在落樱之外删掉了、没再读过。假后端整组写入时照后端的规矩拒掉重复
    let pins = ["生存二", "生存"];
    ipc.overrides.set("get_sidebar_pins", () => pins);
    ipc.overrides.set("set_sidebar_pins", (args) => {
      const next = args.pins as string[];
      const dup = next.find((p, i) => next.indexOf(p) !== i);
      if (dup !== undefined) throw new IpcError("invalid_argument", "侧栏固定列表不合法：同一个实例重复固定", { field: "pins", reason: "duplicate", id: dup });
      pins = next;
      return pins;
    });
    await store.actions.reload("pins");
    await settle();
    expect(store.getState().sidebarPins).toEqual(["生存二", "生存"]);

    // 后端改名时去掉同名旧固定、原位改名；改名之后的固定读取失败，只剩就地迁移
    ipc.overrides.set("rename_instance", () => {
      instances = instances.map((i) => (i.id === "生存" ? { ...i, id: "生存二" } : i));
      pins = ["生存二"];
      return { id: "生存二" };
    });
    ipc.overrides.set("get_sidebar_pins", () => {
      throw new IpcError("io_error", "读取失败：拒绝访问。 (os error 5)");
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    expect(await store.actions.renameInstance("生存", "生存二")).toBe("生存二");
    expect(store.getState().sidebarPins).toEqual(["生存二"]);

    await store.actions.togglePin("创造");
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存二", "创造"] }]);
    expect(pins).toEqual(["生存二", "创造"]);
    expect(store.getState().sidebarPins).toEqual(["生存二", "创造"]);
  });
});

describe("删除实例时取消它的全部任务", () => {
  it("3 个运行中、2 个排队：排队的不再被拉起，运行中的都取消并落定后才删除目录", async () => {
    const running = new Map<string, Deferred<unknown>>();
    ipc.overrides.set("install_resource", (args) => {
      const d = deferred<unknown>();
      running.set(String(args.taskId), d);
      return d.promise;
    });
    ipc.overrides.set("cancel_task", (args) => {
      const d = running.get(String(args.taskId));
      if (d === undefined) return false;
      d.reject(cancelledError());
      return true;
    });
    let activeAtDelete: number | null = null;
    ipc.overrides.set("delete_instance", () => {
      activeAtDelete = store.getState().tasks.filter(isActiveTask).length;
      instances = instances.filter((i) => i.id !== "生存");
      return null;
    });
    for (const project of ["a", "b", "c", "d", "e"]) {
      await store.actions.installResource({
        resourceType: "resource_pack",
        platform: "modrinth",
        projectId: project,
        name: `材质 ${project}`,
        targets: [{ instanceId: "生存", fileVersionId: `${project}-1`, world: null, optional: [] }],
      });
    }
    // 另一个实例的任务不受影响
    await store.actions.installResource({
      resourceType: "resource_pack",
      platform: "modrinth",
      projectId: "f",
      name: "材质 f",
      targets: [{ instanceId: "创造", fileVersionId: "f-1", world: null, optional: [] }],
    });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["running", "running", "running", "queued", "queued", "queued"]);

    await store.actions.deleteInstance("生存", 0);
    await settle();

    expect(activeAtDelete).toBe(1);
    expect(callsOf(ipc, "cancel_task")).toHaveLength(3);
    // 排队的两个从没发出过命令；另一个实例的任务在通道空出后开始
    expect(callsOf(ipc, "install_resource").map((a) => a.versionId)).toEqual(["生存", "生存", "生存", "创造"]);
    const byInstance = store.getState().tasks.map((t) => [t.instanceId, t.status]);
    expect(byInstance).toEqual([
      ["生存", "cancelled"],
      ["生存", "cancelled"],
      ["生存", "cancelled"],
      ["生存", "cancelled"],
      ["生存", "cancelled"],
      ["创造", "running"],
    ]);
    expect(store.getState().instances.map((i) => i.id)).toEqual(["创造"]);
  });
});

describe("新建实例入队即成为当前实例，侧栏有空位时安装期间就固定", () => {
  const spec = { name: "新世界", mcVersion: "1.21.1", loader: "vanilla" as const, loaderVersion: null, cover: "grass" };
  let install: Deferred<{ id: string }>;

  async function restart(pins: string[]): Promise<void> {
    store.stop();
    resetRecorder(ipc);
    bootOverrides(ipc, { pins });
    instances = [instanceDto("生存"), instanceDto("创造")];
    ipc.overrides.set("list_instances", () => instances);
    install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    store = await startedStore();
  }

  async function finish(): Promise<void> {
    instances = [...instances.filter((i) => i.id !== "新世界"), instanceDto("新世界")];
    install.resolve({ id: "新世界" });
    await settle();
  }

  /** 装到一半时别的重扫扫到了盘上的半成品目录：还没写版本 JSON，扫出来损坏、没有版本，扫描项接替了占位项。 */
  async function scannedHalfway(): Promise<void> {
    instances = [...instances, instanceDto("新世界", { status: "broken", mc_version: null, loaders: [], activity: "installing" })];
    await store.actions.refreshInstances();
    await settle();
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ placeholder: false, status: "installing" });
  }

  it("有空位：占位项排在侧栏末尾并设为当前实例；装好后写进固定列表", async () => {
    await restart(["生存"]);
    await store.actions.createInstance(spec);
    expect(store.getState().selectedInstanceId).toBe("新世界");
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "新世界" }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ placeholder: true, pinned: true, status: "installing" });
    // 实例目录装好前后端不认这个 id，不写固定列表
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);

    await finish();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "新世界"] }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
  });

  it("还没写进固定列表的固定项单独标出：安装期间是自动固定的占位项，内容没变时沿用同一份，装好写进之后为空", async () => {
    await restart(["生存"]);
    expect(store.getState().unsavedPins).toEqual([]);
    await store.actions.createInstance(spec);
    expect(store.getState().unsavedPins).toEqual(["新世界"]);
    const unsaved = store.getState().unsavedPins;
    // 重扫换了实例列表，标出的内容没变：同一份引用，按引用订阅它的组件不跟着重渲染
    await store.actions.refreshInstances();
    await settle();
    expect(callsOf(ipc, "list_instances").length).toBeGreaterThan(1);
    expect(store.getState().unsavedPins).toBe(unsaved);
    await finish();
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
    expect(store.getState().unsavedPins).toEqual([]);
  });

  it("侧栏已满 5 个：不固定，装好后也不固定", async () => {
    await restart(["a", "b", "c", "d", "e"]);
    await store.actions.createInstance(spec);
    expect(store.getState().sidebarPins).toEqual(["a", "b", "c", "d", "e"]);
    expect(store.getState().unsavedPins).toEqual([]);
    await finish();
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
  });

  it("安装期间取消固定：只改装好后的打算，不调后端；拖动排序不把占位项写进固定列表", async () => {
    await restart(["生存"]);
    await store.actions.createInstance(spec);
    await store.actions.setSidebarPins(["新世界", "生存"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存"] }]);
    await store.actions.togglePin("新世界");
    expect(store.getState().sidebarPins).toEqual(["生存"]);
    expect(store.getState().unsavedPins).toEqual([]);
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(1);
    await finish();
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(1);
  });

  it("新建流程收尾再设一次当前实例时不重复写配置", async () => {
    await restart([]);
    await store.actions.createInstance(spec);
    await store.actions.selectInstance("新世界");
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "新世界" }]);
    await store.actions.selectInstance("生存");
    expect(callsOf(ipc, "update_config")).toEqual([{ selectedVersion: "新世界" }, { selectedVersion: "生存" }]);
  });

  it("占位项占着第 5 个位置时，再固定别的实例按已满处理", async () => {
    await restart(["a", "b", "c", "d"]);
    await store.actions.createInstance(spec);
    await store.actions.togglePin("创造");
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    expect(store.getState().toasts.map((t) => t.tone)).toContain("warning");
  });

  it("装到一半被重扫扫到半成品目录：扫描项接替占位项后仍排在侧栏末尾、仍只在派生里固定，中间没有一拍离开侧栏；装好后写进固定列表", async () => {
    await restart(["生存"]);
    await store.actions.createInstance(spec);
    const inSidebar: boolean[] = [];
    const off = store.subscribe(() => inSidebar.push(store.getState().sidebarPins.includes("新世界")));
    await scannedHalfway();
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
    expect(store.getState().unsavedPins).toEqual(["新世界"]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ placeholder: false, pinned: true });
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);

    await finish();
    off();
    expect(inSidebar.length).toBeGreaterThan(0);
    expect(inSidebar).not.toContain(false);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "新世界"] }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
    expect(store.getState().unsavedPins).toEqual([]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ status: "ready", pinned: true });
  });

  it("装到一半被扫到之后拖动排序、取消固定：都不把它写进固定列表，只改装好后的打算", async () => {
    await restart(["生存"]);
    await store.actions.createInstance(spec);
    await scannedHalfway();
    await store.actions.setSidebarPins(["新世界", "生存"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存"] }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);

    await store.actions.togglePin("新世界");
    expect(store.getState().sidebarPins).toEqual(["生存"]);
    expect(store.getState().unsavedPins).toEqual([]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ pinned: false });
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(1);

    await finish();
    expect(callsOf(ipc, "set_sidebar_pins")).toHaveLength(1);
    expect(store.getState().sidebarPins).toEqual(["生存"]);
  });

  it("半成品目录被扫到后读回的固定列表里早就有它（配置里留着同名的旧固定）：它是真的固定项，拖动排序照常写进去", async () => {
    await restart(["生存"]);
    await store.actions.createInstance(spec);
    await scannedHalfway();
    ipc.overrides.set("get_sidebar_pins", () => ["新世界", "生存"]);
    await store.actions.reload("pins");
    await settle();
    expect(store.getState().sidebarPins).toEqual(["新世界", "生存"]);
    expect(store.getState().unsavedPins).toEqual([]);

    await store.actions.setSidebarPins(["生存", "新世界"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "新世界"] }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
  });

  /**
   * 固定列表读到的时候同名的旧实例还在，之后在落樱之外删掉了、没再读过：手里的列表还留着它。新建结束时后端去掉了配置里的
   * 这一项（假后端在装好的那一刻改成去掉之后的列表），落地按后端重读再定。
   */
  async function landOverStalePin(bootPins: string[], afterDrop: string[]): Promise<void> {
    await restart(bootPins);
    await store.actions.createInstance(spec);
    expect(store.getState().sidebarPins).toEqual(bootPins);
    ipc.overrides.set("get_sidebar_pins", () => afterDrop);
    await finish();
  }

  it("手里的固定列表还留着同名旧实例、侧栏有空位：落地重读后按自动固定追加到末尾", async () => {
    await landOverStalePin(["新世界", "生存"], ["生存"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["生存", "新世界"] }]);
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);
    expect(store.getState().unsavedPins).toEqual([]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ status: "ready", pinned: true });
  });

  it("手里的固定列表还留着同名旧实例、侧栏已满：落地重读后新实例不固定，也不写固定列表", async () => {
    await landOverStalePin(["a", "b", "新世界", "c", "d"], ["a", "b", "c", "d"]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    expect(store.getState().sidebarPins).toEqual(["a", "b", "c", "d"]);
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ status: "ready", pinned: false });
  });

  it.each([
    {
      ending: "失败，盘上留下未完成的目录",
      end: () => install.reject(new IpcError("download_failed", "下载源暂时不可用")),
      onDisk: () => [...instances.filter((i) => i.id !== "新世界"), instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [] })],
      left: ["生存", "创造", "新世界"],
    },
    {
      ending: "取消，后端删掉半成品",
      end: () => store.actions.cancelTask(store.getState().tasks[0].id),
      onDisk: () => instances.filter((i) => i.id !== "新世界"),
      left: ["生存", "创造"],
    },
  ])("装到一半被扫到之后$ending：固定留到这次结束触发的重扫落定，然后撤掉，不写进固定列表", async ({ end, onDisk, left }) => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await restart(["生存"]);
    ipc.overrides.set("cancel_task", () => {
      install.reject(cancelledError());
      return true;
    });
    let scan: Deferred<InstanceDto[]> | null = null;
    ipc.overrides.set("list_instances", () => (scan === null ? instances : scan.promise));
    await store.actions.createInstance(spec);
    await scannedHalfway();
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);

    scan = deferred<InstanceDto[]>();
    await end();
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).not.toContain("running");
    expect(store.getState().sidebarPins).toEqual(["生存", "新世界"]);

    instances = onDisk();
    scan.resolve(instances);
    scan = null;
    await settle();
    expect(store.getState().instances.map((i) => i.id)).toEqual(left);
    expect(store.getState().sidebarPins).toEqual(["生存"]);
    expect(store.getState().unsavedPins).toEqual([]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
  });
});

describe("新建与导入结束后，占位项留到这次结束触发的重扫落定", () => {
  const spec = { name: "新世界", mcVersion: "1.21.1", loader: "fabric" as const, loaderVersion: "0.16.10", cover: "grass" };
  let install: Deferred<{ id: string }>;
  /** 非 null 时实例列表的下一次请求挂在它上面。 */
  let scan: Deferred<InstanceDto[]> | null;

  beforeEach(() => {
    install = deferred<{ id: string }>();
    scan = null;
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("list_instances", () => (scan === null ? instances : scan.promise));
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
  });

  const ids = () => store.getState().instances.map((i) => i.id);
  const entry = () => store.getState().instances.find((i) => i.id === "新世界");

  it("装好：任务已完成、落地重扫还没回来时占位项仍在；重扫回来在同一次更新里换成扫描项，不重复", async () => {
    await store.actions.createInstance(spec);
    await settle();
    scan = deferred<InstanceDto[]>();
    install.resolve({ id: "新世界" });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(entry()).toMatchObject({ placeholder: true, status: "installing", mcVersion: "1.21.1", loader: "fabric" });

    const seen: (boolean | null)[] = [];
    const off = store.subscribe(() => {
      const current = entry();
      seen.push(current === undefined ? null : current.placeholder);
    });
    instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
    scan.resolve(instances);
    await settle();
    off();
    // 中间没有一次是「列表里没有它」
    expect(seen).not.toContain(null);
    expect(entry()).toMatchObject({ placeholder: false, status: "ready" });
    expect(ids()).toEqual(["生存", "创造", "新世界"]);
    expect(store.getState().toasts.map((t) => t.title)).toContain("「新世界」已安装完成");
  });

  it("失败且盘上没留目录：重扫回来之前占位项仍在，重扫回来后移除", async () => {
    await store.actions.createInstance(spec);
    await settle();
    scan = deferred<InstanceDto[]>();
    install.reject(new IpcError("download_failed", "下载源暂时不可用"));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(entry()).toMatchObject({ placeholder: true });
    scan.resolve(instances);
    await settle();
    expect(ids()).toEqual(["生存", "创造"]);
  });

  it("失败且盘上留了未完成的目录：由扫描项接替，实例一直在列表里", async () => {
    await store.actions.createInstance(spec);
    await settle();
    scan = deferred<InstanceDto[]>();
    install.reject(new IpcError("download_failed", "下载源暂时不可用"));
    await settle();
    expect(entry()).toMatchObject({ placeholder: true });
    instances = [...instances, instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" } })];
    scan.resolve(instances);
    await settle();
    expect(entry()).toMatchObject({ placeholder: false, status: "broken" });
    expect(ids().filter((id) => id === "新世界")).toHaveLength(1);
  });

  it("落地重扫失败：占位项不再留着，失败照常报出", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await store.actions.createInstance(spec);
    await settle();
    scan = deferred<InstanceDto[]>();
    install.resolve({ id: "新世界" });
    await settle();
    expect(entry()).toMatchObject({ placeholder: true });
    scan.reject(new IpcError("io", "目录读不出来"));
    await settle();
    expect(entry()).toBeUndefined();
    expect(store.getState().toasts.map((t) => t.tone)).toContain("error");
  });

  it("导入整合包失败（后端已清理半成品）：同样留到重扫落定", async () => {
    const pack = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => pack.promise);
    await store.actions.installModpack({
      source: { kind: "file", path: "C:/packs/pack.mrpack" },
      name: "整合包",
      cover: "grass",
      packName: "整合包",
      packVersion: "1.0.0",
      modCount: 12,
      mcVersion: "1.20.1",
      loader: "fabric",
      loaderVersion: "0.16.10",
      excludedOptional: [],
    });
    await settle();
    scan = deferred<InstanceDto[]>();
    pack.reject(new IpcError("modpack_invalid", "清单读不出来"));
    await settle();
    expect(store.getState().instances.find((i) => i.id === "整合包")).toMatchObject({ placeholder: true });
    scan.resolve(instances);
    await settle();
    expect(ids()).toEqual(["生存", "创造"]);
  });

  it("用户正在删除它时不留：取消一到占位项就撤下", async () => {
    ipc.overrides.set("cancel_task", () => {
      install.reject(cancelledError());
      return true;
    });
    await store.actions.createInstance(spec);
    await settle();
    scan = deferred<InstanceDto[]>();
    const deleting = store.actions.deleteInstance("新世界", 0);
    await settle();
    expect(entry()).toBeUndefined();
    scan.resolve(instances);
    scan = null;
    await deleting;
    await settle();
    expect(ids()).toEqual(["生存", "创造"]);
  });
});

describe("装好或补全好之后、落地重扫回来之前，实例照旧按安装中派生", () => {
  /** 非 null 时实例列表的下一次请求挂在它上面。 */
  let scan: Deferred<InstanceDto[]> | null;

  beforeEach(() => {
    scan = null;
    ipc.overrides.set("list_instances", () => (scan === null ? instances : scan.promise));
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
  });

  const find = (id: string) => store.getState().instances.find((i) => i.id === id);
  const viewOf = (id: string) => {
    const inst = find(id);
    if (inst === undefined) throw new Error(`列表里没有「${id}」`);
    return launchView(store.getState(), inst);
  };
  const landing = () => (store as unknown as { raw: { landing: readonly string[] } }).raw.landing;

  /** 「生存」在盘上是损坏的，先重扫一次让列表里是这一份。 */
  async function brokenOnDisk(): Promise<void> {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" } }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(find("生存")).toMatchObject({ status: "broken" });
  }

  it("新建：占位项对应的是那个已完成、满格的任务，入口不翻回排队；重扫回来后就绪", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10", cover: "grass" });
    await settle();
    scan = deferred<InstanceDto[]>();
    install.resolve({ id: "新世界" });
    await settle();
    const [task] = store.getState().tasks;
    expect(task).toMatchObject({ status: "done", progress: 1 });
    expect(find("新世界")).toMatchObject({ placeholder: true, status: "installing" });
    expect(viewOf("新世界")).toEqual({ kind: "installing", task, queuePosition: null });

    instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
    scan.resolve(instances);
    await settle();
    expect(find("新世界")).toMatchObject({ placeholder: false, status: "ready" });
    expect(landing()).toEqual([]);
  });

  it("新建：装的过程中扫到过盘上的半成品，装好后、重扫回来前仍是安装中，不先按那一份画成损坏", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10", cover: "grass" });
    await settle();
    // 后端写完版本 JSON 之前、放开实例名之后的那一刻扫到的：损坏、没有版本
    instances = [...instances, instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [] })];
    await store.actions.reload("instances");
    await settle();
    expect(find("新世界")).toMatchObject({ placeholder: false, status: "installing" });

    scan = deferred<InstanceDto[]>();
    install.resolve({ id: "新世界" });
    await settle();
    const [task] = store.getState().tasks;
    expect(task.status).toBe("done");
    expect(find("新世界")).toMatchObject({ placeholder: false, status: "installing", brokenReason: null, mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10" });
    expect(viewOf("新世界")).toEqual({ kind: "installing", task, queuePosition: null });

    instances = instances.map((i) => (i.id === "新世界" ? instanceDto("新世界", { mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.10" }] }) : i));
    scan.resolve(instances);
    await settle();
    expect(find("新世界")).toMatchObject({ status: "ready", brokenReason: null });
    expect(landing()).toEqual([]);
  });

  it("导入整合包：扫到的半成品缺版本时，落地期间沿用入队时的版本与加载器", async () => {
    const pack = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => pack.promise);
    await store.actions.installModpack({
      source: { kind: "file", path: "C:/packs/pack.mrpack" },
      name: "整合包",
      cover: "grass",
      packName: "整合包",
      packVersion: "1.0.0",
      modCount: 12,
      mcVersion: "1.20.1",
      loader: "fabric",
      loaderVersion: "0.16.10",
      excludedOptional: [],
    });
    await settle();
    instances = [...instances, instanceDto("整合包", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [] })];
    await store.actions.reload("instances");
    await settle();

    scan = deferred<InstanceDto[]>();
    pack.resolve({ version_id: "整合包" });
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(find("整合包")).toMatchObject({ placeholder: false, status: "installing", brokenReason: null, mcVersion: "1.20.1", loader: "fabric", loaderVersion: "0.16.10" });

    instances = instances.map((i) => (i.id === "整合包" ? instanceDto("整合包", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.16.10" }] }) : i));
    scan.resolve(instances);
    await settle();
    expect(find("整合包")).toMatchObject({ status: "ready", mcVersion: "1.20.1" });
    expect(landing()).toEqual([]);
  });

  it("补全：任务完成后、重扫回来前仍是安装中，不是补全前扫到的损坏，入口拿到满格的已完成任务；重扫回来后就绪", async () => {
    await brokenOnDisk();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    expect(find("生存")).toMatchObject({ status: "installing" });

    scan = deferred<InstanceDto[]>();
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存") : i));
    repair.resolve({ reinstalled: false, libraries: 3, assets: 0, natives: 0 });
    await settle();
    const [task] = store.getState().tasks;
    expect(task).toMatchObject({ status: "done", progress: 1, spec: { command: "repair_instance" } });
    expect(landing()).toEqual([task.id]);
    expect(find("生存")).toMatchObject({ status: "installing", brokenReason: null });
    expect(viewOf("生存")).toEqual({ kind: "installing", task, queuePosition: null });

    scan.resolve(instances);
    await settle();
    expect(find("生存")).toMatchObject({ status: "ready", brokenReason: null });
    expect(viewOf("生存")).toEqual({ kind: "ready", admission: null });
    expect(landing()).toEqual([]);
    expect(store.getState().toasts.map((t) => t.title)).toContain(TASK_TOAST.repaired("生存").title);
  });

  it("补全失败：不留安装中，重扫回来之前按手里那份损坏的列表画", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await brokenOnDisk();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();

    scan = deferred<InstanceDto[]>();
    repair.reject(new IpcError("network_failed", "连接超时"));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(landing()).toEqual([]);
    expect(find("生存")).toMatchObject({ status: "broken", brokenReason: "缺少版本 JSON" });
    scan.resolve(instances);
    await settle();
    expect(find("生存")).toMatchObject({ status: "broken" });
  });

  it("补全修不好的实例排着补全时按安装中派生、不带修不好的原因、种类与改名目标；补全被拒之后三者跟着损坏回来", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const reason = "缺少版本 JSON，且未记录原先安装的内容。目录中有名为 1.20.1.json 的版本文件，将实例重命名为 1.20.1 后即可识别";
    instances = instances.map((i) =>
      i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, unrepairable: { kind: "no_record", rename_to: "1.20.1" } }) : i,
    );
    await store.actions.reload("instances");
    await settle();
    expect(find("生存")).toMatchObject({ status: "broken", unrepairableReason: reason, unrepairableKind: "no_record", renameTo: "1.20.1" });
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    expect(find("生存")).toMatchObject({ status: "installing", brokenReason: null, unrepairableReason: null, unrepairableKind: null, renameTo: null });

    const refusal = { kind: "unrepairable", unrepairable: { kind: "no_record", rename_to: "1.20.1" }, broken_reason: { kind: "missing_json" } };
    repair.reject(new IpcError("instance_failed", `实例 生存 无法补全：${reason}`, { id: "生存", reason: refusal }));
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(find("生存")).toMatchObject({ status: "broken", brokenReason: "缺少版本 JSON", unrepairableReason: reason, unrepairableKind: "no_record", renameTo: "1.20.1" });
  });

  it("补全成功但落地重扫失败：不卡在安装中，退回手里那份列表，失败照常报出", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await brokenOnDisk();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();

    scan = deferred<InstanceDto[]>();
    repair.resolve({ reinstalled: false, libraries: 3, assets: 0, natives: 0 });
    await settle();
    expect(find("生存")).toMatchObject({ status: "installing" });
    scan.reject(new IpcError("io", "目录读不出来"));
    await settle();
    expect(landing()).toEqual([]);
    expect(find("生存")).toMatchObject({ status: "broken", brokenReason: "缺少版本 JSON" });
    expect(store.getState().toasts.map((t) => t.tone)).toContain("error");
  });
});

describe("装到一半被重扫扫到半成品目录", () => {
  it("扫描项缺版本信息时沿用入队时的版本与加载器；装好重扫后换成扫描到的真实内容", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.10", cover: "grass" });
    await settle();
    // 后端建好了目录、还没写版本 JSON：扫出来没有版本、没有加载器
    instances = [...instances, instanceDto("新世界", { status: "broken", mc_version: null, loaders: [], activity: "installing" })];
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({
      placeholder: false,
      status: "installing",
      mcVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.10",
    });

    instances = instances.map((i) => (i.id === "新世界" ? instanceDto("新世界", { mc_version: "1.21.1", loaders: [{ kind: "fabric", version: "0.16.11" }] }) : i));
    install.resolve({ id: "新世界" });
    await settle();
    // 装好后以盘上为准：这里故意让扫描结果的加载器版本与入队时不同
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ status: "ready", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.11" });
  });

  it("装 Forge 系加载器期间盘上是只合并了原版的版本 JSON：扫出来是原版，照旧显示入队时的加载器", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.20.1", loader: "neoforge", loaderVersion: "47.1.106", cover: "grass" });
    await settle();
    // 处理器在跑：扫到的是给处理器读的那份原版版本 JSON，带着安装标记
    const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: "neoforge" as const, loader_version: "47.1.106", optifine: null }, error: null };
    instances = [...instances, instanceDto("新世界", { mc_version: "1.20.1", loaders: [], activity: "installing", incomplete: pending })];
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({
      placeholder: false,
      status: "installing",
      mcVersion: "1.20.1",
      loader: "neoforge",
      loaderVersion: "47.1.106",
    });
    install.resolve({ id: "新世界" });
    await settle();
  });

  it("重新安装加载器期间扫出来同样是原版：沿用未完成标记里记下的这次要装的内容", async () => {
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: "forge" as const, loader_version: "47.4.29", optifine: null }, error: null };
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], activity: "repairing", incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "生存")).toMatchObject({ status: "installing", mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.4.29" });
  });

  it("补全中的实例扫不出版本时不套用别的任务的内容", async () => {
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [] }) : i));
    await store.actions.reload("instances");
    await settle();
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "生存")).toMatchObject({ status: "installing", mcVersion: null, loader: "vanilla" });
  });

  it("导入整合包：还没写版本 JSON 时沿用入队时的内容；写下之后显示扫到的，入队时缺的加载器版本不盖掉它", async () => {
    const pack = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => pack.promise);
    // 发现页还没读到清单摘要时点的安装：入队时只知道游戏版本与加载器，不知道加载器版本
    await store.actions.installModpack({
      source: { kind: "file", path: "C:/packs/pack.mrpack" },
      name: "整合包",
      cover: "grass",
      packName: "整合包",
      packVersion: "1.0.0",
      modCount: 12,
      mcVersion: "1.20.1",
      loader: "forge",
      loaderVersion: null,
      excludedOptional: [],
    });
    await settle();
    const marker = { kind: "modpack" as const, outcome: "pending" as const, started_at: 1_720_000_000_000, spec: null, error: null };
    const find = () => store.getState().instances.find((i) => i.id === "整合包");
    instances = [...instances, instanceDto("整合包", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [], activity: "installing", incomplete: marker })];
    await store.actions.reload("instances");
    await settle();
    expect(find()).toMatchObject({ placeholder: false, status: "installing", mcVersion: "1.20.1", loader: "forge", loaderVersion: null });

    // 版本 JSON 在下载 Mod 之前就写成了真实内容，之后的重扫扫到的是准的
    instances = instances.map((i) => (i.id === "整合包" ? instanceDto("整合包", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.4.20" }], activity: "installing", incomplete: marker }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(find()).toMatchObject({ placeholder: false, status: "installing", mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.4.20" });
  });
});

describe("带着 install 标记、没有任务在跑的实例", () => {
  // 重装 Forge 途中确认退出：盘上留着只合并了原版的版本 JSON，旁边是记着这次要装 Forge 的 install 标记
  const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: "forge" as const, loader_version: "47.4.29", optifine: null }, error: null };
  const find = (id: string) => store.getState().instances.find((i) => i.id === id);

  beforeEach(async () => {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().tasks).toEqual([]);
  });

  it("照扫到的显示成原版，不按标记显示成 Forge：Mod 入口按显示的加载器放开，后端却按盘上的原版 JSON 解析到共用的 mods 目录", () => {
    expect(find("生存")).toMatchObject({ status: "broken", mcVersion: "1.20.1", loader: "vanilla", loaderVersion: null });
  });

  it("从它排补全：任务详情写标记里的版本与加载器，即后端照标记装回的内容，不是扫到的原版", async () => {
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.kind, t.instanceId, t.title, t.detail])).toEqual([["repair", "生存", "补全「生存」的游戏文件", "1.20.1 · Forge 47.4.29"]]);
    // 补全在跑时 Mod 的改动按安装上锁，这时才按标记显示
    expect(find("生存")).toMatchObject({ status: "installing", mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.4.29" });
  });

  it("新建失败、还没写下版本 JSON：照扫到的显示成没有版本的原版；补全详情写标记里的", async () => {
    const failed = { kind: "install" as const, outcome: "failed" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.21.4", loader: "neoforge" as const, loader_version: "21.4.120", optifine: null }, error: { code: "network_failed", message: "连接超时" } };
    instances = [...instances, instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" }, mc_version: null, loaders: [], incomplete: failed })];
    await store.actions.reload("instances");
    await settle();
    expect(find("新世界")).toMatchObject({ status: "broken", mcVersion: null, loader: "vanilla", loaderVersion: null });
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("新世界");
    await settle();
    expect(store.getState().tasks.map((t) => [t.instanceId, t.detail])).toEqual([["新世界", "1.21.4 · NeoForge 21.4.120"]]);
  });
});

describe("install 标记里的加载器这一版认不出（降级后读到新版写下的标记）", () => {
  const marker: InstanceDto["incomplete"] = {
    kind: "install",
    outcome: "pending",
    started_at: 1_700_000_000_000,
    spec: { mc_version: "1.20.1", loader: "legacyfabric" as never, loader_version: "1.0.0", optifine: null },
    error: null,
  };
  const find = () => store.getState().instances.find((i) => i.id === "生存");

  beforeEach(async () => {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], incomplete: marker }) : i));
    await store.actions.reload("instances");
    await settle();
  });

  it("排补全：详情写扫到的版本与加载器，补全在跑时也显示扫到的，不把认不出的键带进实例", async () => {
    expect(find()).toMatchObject({ status: "broken", mcVersion: "1.20.1", loader: "fabric", loaderVersion: "0.15.11" });
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.instanceId, t.detail])).toEqual([["生存", "1.20.1 · Fabric 0.15.11"]]);
    expect(find()).toMatchObject({ status: "installing", mcVersion: "1.20.1", loader: "fabric", loaderVersion: "0.15.11" });
  });

  it("重新安装加载器期间重扫到这个标记：照旧显示扫到的", async () => {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }] }) : i));
    await store.actions.reload("instances");
    await settle();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存", { reinstallLoader: true });
    await settle();
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "fabric", version: "0.15.11" }], activity: "repairing", incomplete: marker }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(find()).toMatchObject({ status: "installing", mcVersion: "1.20.1", loader: "fabric", loaderVersion: "0.15.11" });
  });
});

describe("补全失败的通知", () => {
  it("标题说的是补全，不是下载", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    ipc.overrides.set("repair_instance", () => Promise.reject(new IpcError("files_failed", "两个文件没下完")));
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().toasts.map((t) => [t.title, t.body])).toEqual([["补全「生存」的游戏文件失败", "两个文件没下完"]]);
  });
});

describe("单独安装 OptiFine 的实例", () => {
  it("补全与重新安装加载器的任务详情带上 OptiFine，写法与新建时选的一样", async () => {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] }) : i));
    await store.actions.reload("instances");
    await settle();
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存", { reinstallLoader: true });
    await settle();
    expect(store.getState().tasks.map((t) => [t.title, t.detail])).toEqual([["重新安装「生存」的加载器", "1.20.1 · OptiFine HD U I6"]]);
  });

  it("带着 install 标记、盘上还是原版时，补全详情照标记写上 OptiFine", async () => {
    // 重新安装 OptiFine 途中退出：盘上是补丁前的原版 JSON，标记里记着要装回的 OptiFine
    const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: null, loader_version: null, optifine: "HD_U_I6" }, error: null };
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.title, t.detail])).toEqual([["补全「生存」的游戏文件", "1.20.1 · OptiFine HD U I6"]]);
  });

  it("重新安装期间重扫到补丁前的原版 JSON：实例照标记带着 OptiFine 标签，与任务详情一致", async () => {
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] }) : i));
    await store.actions.reload("instances");
    await settle();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存", { reinstallLoader: true });
    await settle();
    const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: null, loader_version: null, optifine: "HD_U_I6" }, error: null };
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], activity: "repairing", incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "生存")).toMatchObject({
      status: "installing",
      mcVersion: "1.20.1",
      loader: "vanilla",
      extraLoaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }],
    });
  });

  it("与 Forge 一起安装的 OptiFine 放进 mods、装好后扫不出：照标记补全期间同样不给 OptiFine 标签", async () => {
    // 新建 Forge 加 OptiFine 中途失败留下的标记，之后点修复照它补全
    const pending = { kind: "install" as const, outcome: "pending" as const, started_at: 1_700_000_000_000, spec: { mc_version: "1.20.1", loader: "forge" as const, loader_version: "47.2.18", optifine: "HD_U_I6" }, error: null };
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    await store.actions.repairInstance("生存");
    await settle();
    instances = instances.map((i) => (i.id === "生存" ? instanceDto("生存", { mc_version: "1.20.1", loaders: [], activity: "repairing", incomplete: pending }) : i));
    await store.actions.reload("instances");
    await settle();
    expect(store.getState().instances.find((i) => i.id === "生存")).toMatchObject({
      status: "installing",
      mcVersion: "1.20.1",
      loader: "forge",
      loaderVersion: "47.2.18",
      extraLoaders: [],
    });
  });

  it("新建时单独安装 OptiFine：安装期间占位项与扫到的半成品目录都带 OptiFine 标签，装好后以扫到的为准", async () => {
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
    const find = () => store.getState().instances.find((i) => i.id === "新世界");
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.20.1", loader: "vanilla", loaderVersion: null, cover: "grass", optifine: "HD_U_I6" });
    await settle();
    expect(find()).toMatchObject({ placeholder: true, status: "installing", mcVersion: "1.20.1", loader: "vanilla", extraLoaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] });

    // 还没打上 OptiFine 的补丁：盘上是原版 JSON，扫不出 OptiFine
    instances = [...instances, instanceDto("新世界", { mc_version: "1.20.1", loaders: [], activity: "installing" })];
    await store.actions.reload("instances");
    await settle();
    expect(find()).toMatchObject({ placeholder: false, status: "installing", mcVersion: "1.20.1", loader: "vanilla", extraLoaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] });

    instances = instances.map((i) => (i.id === "新世界" ? instanceDto("新世界", { mc_version: "1.20.1", loaders: [{ kind: "optifine", version: "1.20.1_HD_U_I5" }] }) : i));
    install.resolve({ id: "新世界" });
    await settle();
    expect(find()).toMatchObject({ status: "ready", loader: "vanilla", extraLoaders: [{ kind: "optifine", version: "1.20.1_HD_U_I5" }] });
  });

  it("新建时与 Forge 一起安装 OptiFine：放进 mods、装好后扫不出，安装期间同样不给 OptiFine 标签", async () => {
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.2.18", cover: "grass", optifine: "HD_U_I6" });
    await settle();
    expect(store.getState().instances.find((i) => i.id === "新世界")).toMatchObject({ placeholder: true, status: "installing", loader: "forge", extraLoaders: [] });
  });
});

describe("少量资源文件没下完", () => {
  const toasts = () => store.getState().toasts.map((t) => [t.tone, t.title, t.body]);

  it("补全照常完成，完成通知之后再说缺几个、什么时候补", async () => {
    ipc.overrides.set("repair_instance", () => ({ reinstalled: false, libraries: 40, assets: 3400, natives: 0, missing_assets: 3 }));
    await store.actions.repairInstance("生存");
    await settle();
    expect(store.getState().tasks.map((t) => [t.spec.command, t.status])).toEqual([["repair_instance", "done"]]);
    expect(toasts()).toEqual([
      ["success", "「生存」已修复", undefined],
      ["info", "「生存」有 3 个资源文件未下载完", "启动游戏前会自动补全"],
    ]);
  });

  it("新建照常完成，同样带一条", async () => {
    ipc.overrides.set("install_version", () => {
      instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
      return { id: "新世界", mc_version: "1.21.1", loader: null, libraries: 40, assets: 3400, natives: 0, template: null, missing_assets: 12 };
    });
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    stubInstanceSettings();
    await store.actions.createInstance({ name: "新世界", mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" });
    await settle();
    expect(toasts()).toEqual([
      ["success", "「新世界」已安装完成", undefined],
      ["info", "「新世界」有 12 个资源文件未下载完", "启动游戏前会自动补全"],
    ]);
  });
});

describe("启动前没补全的资源文件", () => {
  const warnings = () =>
    store
      .getState()
      .toasts.filter((t) => t.tone === "warning")
      .map((t) => [t.title, t.body]);

  it("波及整局游戏时，游戏起来后说清会看到什么", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 7, offline: false, asset_effects: ["glyphs", "language"] }));
    await store.actions.launch("生存");
    expect(sessionOf(store.getState(), "生存")).toMatchObject({ phase: "running" });
    expect(warnings()).toEqual([["「生存」的部分资源文件未下载完", "本次游戏可能中文显示为方块、界面变为英文。下次启动前将再次补全"]]);
  });

  it("只少几段声音或一个不缺时后端不带这一项，也就没有通知", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 7, offline: false }));
    await store.actions.launch("生存");
    expect(sessionOf(store.getState(), "生存")).toMatchObject({ phase: "running" });
    expect(warnings()).toEqual([]);
  });
});

describe("共用截图文件夹没用上", () => {
  const warnings = () =>
    store
      .getState()
      .toasts.filter((t) => t.tone === "warning")
      .map((t) => [t.title, t.body]);

  it("游戏起来后说清截图存在哪里", async () => {
    ipc.overrides.set("launch_game", () => ({ pid: 7, offline: false, screenshots_not_shared: true }));
    await store.actions.launch("生存");
    expect(sessionOf(store.getState(), "生存")).toMatchObject({ phase: "running" });
    expect(warnings()).toEqual([["「生存」无法共用截图文件夹", "截图仍保存在实例自己的文件夹，原因见启动日志"]]);
  });
});

describe("重试失败的新建", () => {
  const spec = { name: "新世界", mcVersion: "1.21.1", loader: "fabric" as const, loaderVersion: "0.16.10", cover: "grass" };
  /** 后端失败时保留的目录：带着安装标记，结局是失败。 */
  const leftover = () =>
    instanceDto("新世界", {
      status: "broken",
      broken_reason: { kind: "missing_json" },
      mc_version: null,
      incomplete: { kind: "install", outcome: "failed", started_at: 1_720_000_000_000, spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null }, error: { code: "network_failed", message: "连接超时" } },
    });

  beforeEach(() => {
    ipc.overrides.set("install_version", () => Promise.reject(new IpcError("network_failed", "连接超时")));
    ipc.overrides.set("repair_instance", () => new Promise(() => undefined));
    vi.spyOn(console, "error").mockImplementation(() => undefined);
  });

  const commands = () => store.getState().tasks.map((t) => [t.spec.command, t.status]);

  it("盘上留下了带安装标记的目录：重试改排补全，失败的新建那一行撤下", async () => {
    // 失败后的那次重扫才会扫到它：先备好盘上的样子再入队（安装一入队就失败）
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();
    expect(commands()).toEqual([["install_version", "failed"]]);
    const failed = store.getState().tasks[0];

    store.actions.retryTask(failed.id);
    await settle();
    // 照原样重跑会以名称重复失败，所以不再调 install_version
    expect(callsOf(ipc, "install_version")).toHaveLength(1);
    expect(callsOf(ipc, "repair_instance").map((a) => a.id)).toEqual(["新世界"]);
    expect(commands()).toEqual([["repair_instance", "running"]]);
    expect(store.getState().tasks.some((t) => t.id === failed.id)).toBe(false);
  });

  it("「全部重试」同样改排补全，并计入重试个数", async () => {
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();
    expect(store.actions.retryFailedTasks()).toBe(1);
    await settle();
    expect(commands()).toEqual([["repair_instance", "running"]]);
    expect(callsOf(ipc, "install_version")).toHaveLength(1);
  });

  it("「全部重试」时补全已在跑：静默跳过，不逐条提示重复，失败的那一行留着", async () => {
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();
    await store.actions.repairInstance("新世界");
    await settle();
    const toasts = store.getState().toasts.length;
    expect(store.actions.retryFailedTasks()).toBe(0);
    expect(store.getState().toasts).toHaveLength(toasts);
    expect(commands()).toEqual([
      ["install_version", "failed"],
      ["repair_instance", "running"],
    ]);
  });

  it("盘上没留目录：重试照原样重跑 install_version", async () => {
    await store.actions.createInstance(spec);
    await settle();
    store.actions.retryTask(store.getState().tasks[0].id);
    await settle();
    expect(callsOf(ipc, "install_version")).toHaveLength(2);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
  });

  it("从实例库修好之后：失败的新建那一行撤下，不留一个点了只会撞名的重试", async () => {
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();
    expect(commands()).toEqual([["install_version", "failed"]]);

    ipc.overrides.set("repair_instance", () => ({ reinstalled: true, libraries: 1, assets: 0, natives: 0 }));
    instances = instances.map((i) => (i.id === "新世界" ? instanceDto("新世界", { mc_version: "1.21.1" }) : i));
    await store.actions.repairInstance("新世界");
    await settle();

    expect(commands()).toEqual([["repair_instance", "done"]]);
  });

  it("补全再次失败：失败的新建那一行留着，实例还没好", async () => {
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();

    ipc.overrides.set("repair_instance", () => Promise.reject(new IpcError("network_failed", "连接超时")));
    await store.actions.repairInstance("新世界");
    await settle();

    expect(commands()).toEqual([
      ["install_version", "failed"],
      ["repair_instance", "failed"],
    ]);
  });

  it("补全成功只撤同一实例的行：别的实例失败的新建还在", async () => {
    instances = [...instances, leftover()];
    await store.actions.createInstance(spec);
    await settle();
    await store.actions.createInstance({ ...spec, name: "另一个世界" });
    await settle();
    expect(commands()).toEqual([
      ["install_version", "failed"],
      ["install_version", "failed"],
    ]);

    ipc.overrides.set("repair_instance", () => ({ reinstalled: true, libraries: 1, assets: 0, natives: 0 }));
    instances = instances.map((i) => (i.id === "新世界" ? instanceDto("新世界", { mc_version: "1.21.1" }) : i));
    await store.actions.repairInstance("新世界");
    await settle();

    expect(store.getState().tasks.filter((t) => t.status === "failed").map((t) => t.instanceId)).toEqual(["另一个世界"]);
  });

  it("同名目录不是安装留下的（例如已有实例改名撞上）：不改排补全", async () => {
    instances = [...instances, instanceDto("新世界")];
    await store.actions.createInstance(spec);
    await settle();
    store.actions.retryTask(store.getState().tasks[0].id);
    await settle();
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(callsOf(ipc, "install_version")).toHaveLength(2);
  });
});

describe("删除还在安装的新建实例", () => {
  const spec = { name: "新世界", mcVersion: "1.21.1", loader: "vanilla" as const, loaderVersion: null, cover: "grass" };
  let install: Deferred<{ id: string }>;

  beforeEach(() => {
    install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    const settings = { description: null, cover: null, cover_image: null, background: "follow", background_image: null, isolation: "follow_global", memory_mb: null, java: "auto", jvm_args: "", resolution: { width: 854, height: 480 }, fullscreen: false, window_follows_global: null };
    ipc.overrides.set("get_instance_settings", () => settings);
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    ipc.overrides.set("delete_instance", (args) => {
      const existed = instances.some((i) => i.id === args.id);
      instances = instances.filter((i) => i.id !== args.id);
      return { existed };
    });
  });

  it("安装恰好在取消宽限期内做完：接着删掉装好的实例，不写封面、不固定、不弹「已安装完成」", async () => {
    // 取消到达时安装正在运行；它没观察到令牌就做完了，后端照常返回成功
    ipc.overrides.set("cancel_task", () => true);
    await store.actions.createInstance(spec);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["running"]);

    const deleting = store.actions.deleteInstance("新世界", 0);
    await settle();
    instances = [...instances, instanceDto("新世界")];
    install.resolve({ id: "新世界" });
    await deleting;
    await settle();

    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "新世界" }]);
    expect(instances.map((i) => i.id)).toEqual(["生存", "创造"]);
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存", "创造"]);
    expect(callsOf(ipc, "set_instance_settings")).toEqual([]);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([]);
    const titles = store.getState().toasts.map((t) => t.title);
    expect(titles).toContain("已删除「新世界」");
    expect(titles).not.toContain("「新世界」已安装完成");
  });

  it("取消到达前安装就失败、留下了未完成的实例：同样删掉它", async () => {
    ipc.overrides.set("cancel_task", () => false);
    await store.actions.createInstance(spec);
    await settle();
    const deleting = store.actions.deleteInstance("新世界", 0);
    instances = [...instances, instanceDto("新世界", { status: "broken", broken_reason: { kind: "missing_json" } })];
    install.reject(new IpcError("download_failed", "下载源暂时不可用"));
    await deleting;
    await settle();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "新世界" }]);
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存", "创造"]);
  });

  it("取消赶上了：后端已经删掉半成品，不再调删除命令", async () => {
    ipc.overrides.set("cancel_task", () => {
      install.reject(cancelledError());
      return true;
    });
    await store.actions.createInstance(spec);
    await settle();
    await store.actions.deleteInstance("新世界", 0);
    await settle();
    expect(callsOf(ipc, "delete_instance")).toEqual([]);
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["cancelled"]);
    expect(store.getState().instances.map((i) => i.id)).toEqual(["生存", "创造"]);
    expect(store.getState().toasts.map((t) => t.title)).toContain("已删除「新世界」");
  });

  it("直接取消新建：后端删掉半成品时一并去掉了当前选中，前端重读设置，不再留着已删的名字", async () => {
    ipc.overrides.set("cancel_task", () => {
      install.reject(cancelledError());
      return true;
    });
    await store.actions.createInstance(spec);
    await settle();
    expect(store.getState().settings?.selectedVersion).toBe("新世界");
    ipc.overrides.set("get_config", () => configDto({ selected_version: null }));
    await store.actions.cancelTask(store.getState().tasks[0].id);
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["cancelled"]);
    expect(store.getState().settings?.selectedVersion).toBeNull();
  });

  it("删除已有实例时补全恰好做完：不弹「已修复」，照常删除", async () => {
    const repair = deferred<unknown>();
    ipc.overrides.set("repair_instance", () => repair.promise);
    ipc.overrides.set("cancel_task", () => true);
    await store.actions.repairInstance("生存");
    await settle();
    const deleting = store.actions.deleteInstance("生存", 0);
    await settle();
    repair.resolve({ reinstalled: false, libraries: 0, assets: 0, natives: 0 });
    await deleting;
    await settle();
    expect(callsOf(ipc, "delete_instance")).toEqual([{ id: "生存" }]);
    const titles = store.getState().toasts.map((t) => t.title);
    expect(titles).not.toContain("「生存」已修复");
    expect(titles).toContain("已删除「生存」");
  });
});

describe("重启后重试上次关闭时中断的新建与导入", () => {
  /** 上次关闭时还在跑的任务：重启后恢复为「关闭时中断」的失败。 */
  function interrupted(id: string, kind: TaskRecordDto["kind"], instanceId: string, command: string, args: Record<string, unknown>): TaskRecordDto {
    return {
      id,
      kind,
      title: `任务 ${id}`,
      detail: "",
      instance_id: instanceId,
      status: "running",
      progress: 0.3,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: null,
      created_at: 1_719_999_000_000,
      finished_at: null,
      game_dir: "D:/Games/.minecraft",
      spec: { command, args },
    };
  }

  async function restartWith(record: TaskRecordDto): Promise<void> {
    store.stop();
    ipc.overrides.set("load_task_journal", () => ({ seq: 0, tasks: [record] }));
    store = await startedStore();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);
  }

  const entry = (id: string) => store.getState().instances.find((i) => i.id === id);

  it("新建：重试期间实例列表里有按命令参数推出的占位项；装好后由扫描项接替并自动固定", async () => {
    await restartWith(
      interrupted("t-old", "game", "新世界", "install_version", { id: "1.21.1", loader: "fabric", loaderVersion: "0.16.0", targetName: "新世界" }),
    );
    const install = deferred<{ id: string }>();
    ipc.overrides.set("install_version", () => install.promise);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    store.actions.retryTask("t-old");
    await settle();
    expect(callsOf(ipc, "install_version")).toHaveLength(1);
    expect(entry("新世界")).toMatchObject({ placeholder: true, status: "installing", mcVersion: "1.21.1", loader: "fabric", loaderVersion: "0.16.0" });
    expect(store.getState().sidebarPins).toEqual(["新世界"]);

    instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
    install.resolve({ id: "新世界" });
    await settle();
    expect(entry("新世界")).toMatchObject({ placeholder: false, status: "ready" });
    expect(store.getState().instances.filter((i) => i.id === "新世界")).toHaveLength(1);
    expect(callsOf(ipc, "set_sidebar_pins")).toEqual([{ pins: ["新世界"] }]);
  });

  it("新建时单独安装了 OptiFine：重试期间的占位项按参数里的 optifine 带上 OptiFine 标签", async () => {
    await restartWith(
      interrupted("t-old", "game", "新世界", "install_version", { id: "1.20.1", loader: null, loaderVersion: null, targetName: "新世界", useTemplate: false, optifine: "HD_U_I6" }),
    );
    ipc.overrides.set("install_version", () => new Promise(() => undefined));
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);
    store.actions.retryTask("t-old");
    await settle();
    expect(entry("新世界")).toMatchObject({ placeholder: true, status: "installing", mcVersion: "1.20.1", loader: "vanilla", extraLoaders: [{ kind: "optifine", version: "1.20.1_HD_U_I6" }] });
  });

  it("中断前其实已经装完：重试撤下这一行并提示，不重跑 install_version 撞名", async () => {
    instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
    await restartWith(interrupted("t-old", "game", "新世界", "install_version", { id: "1.21.1", loader: null, loaderVersion: null, targetName: "新世界" }));

    store.actions.retryTask("t-old");
    await settle();

    expect(callsOf(ipc, "install_version")).toEqual([]);
    expect(callsOf(ipc, "repair_instance")).toEqual([]);
    expect(store.getState().tasks).toEqual([]);
    expect(store.getState().toasts.map((t) => t.title)).toContain(TASK_TOAST.installFinishedBeforeInterrupt("新世界").title);
  });

  it("「全部重试」遇到中断前已经装完的新建：撤下这一行，不计入重试个数", async () => {
    instances = [...instances, instanceDto("新世界", { mc_version: "1.21.1" })];
    await restartWith(interrupted("t-old", "game", "新世界", "install_version", { id: "1.21.1", loader: null, loaderVersion: null, targetName: "新世界" }));

    expect(store.actions.retryFailedTasks()).toBe(0);
    await settle();

    expect(callsOf(ipc, "install_version")).toEqual([]);
    expect(store.getState().tasks).toEqual([]);
  });

  it("导入整合包：全部重试期间同样有占位项、按有空位就固定排在侧栏末尾，失败后重扫落定才一起撤下", async () => {
    await restartWith(interrupted("t-pack", "modpack", "整合包", "install_modpack", { source: { kind: "file", path: "C:/packs/pack.mrpack" }, name: "整合包" }));
    const pack = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => pack.promise);
    expect(store.actions.retryFailedTasks()).toBe(1);
    await settle();
    expect(entry("整合包")).toMatchObject({ placeholder: true, status: "installing", pinned: true });
    expect(store.getState().sidebarPins).toEqual(["整合包"]);

    const scan = deferred<InstanceDto[]>();
    ipc.overrides.set("list_instances", () => scan.promise);
    pack.reject(new IpcError("modpack_invalid", "清单读不出来"));
    await settle();
    expect(entry("整合包")).toMatchObject({ placeholder: true });
    expect(store.getState().sidebarPins).toEqual(["整合包"]);
    scan.resolve(instances);
    await settle();
    expect(entry("整合包")).toBeUndefined();
    expect(store.getState().sidebarPins).toEqual([]);
  });

  it("导入整合包：重试后写下了版本 JSON、正在下载 Mod 时重扫，显示扫到的版本与加载器，不是恢复出来的「原版 · 版本未知」", async () => {
    await restartWith(interrupted("t-pack", "modpack", "整合包", "install_modpack", { source: { kind: "file", path: "C:/packs/pack.mrpack" }, name: "整合包" }));
    const pack = deferred<unknown>();
    ipc.overrides.set("install_modpack", () => pack.promise);
    store.actions.retryTask("t-pack");
    await settle();
    // 恢复出来的任务只有命令参数：不知道版本与加载器
    expect(entry("整合包")).toMatchObject({ placeholder: true, status: "installing", mcVersion: null, loader: "vanilla", loaderVersion: null });

    const marker = { kind: "modpack" as const, outcome: "pending" as const, started_at: 1_720_000_000_000, spec: null, error: null };
    instances = [...instances, instanceDto("整合包", { mc_version: "1.20.1", loaders: [{ kind: "forge", version: "47.4.20" }], activity: "installing", incomplete: marker })];
    await store.actions.reload("instances");
    await settle();
    expect(entry("整合包")).toMatchObject({ placeholder: false, status: "installing", mcVersion: "1.20.1", loader: "forge", loaderVersion: "47.4.20" });
  });
});
