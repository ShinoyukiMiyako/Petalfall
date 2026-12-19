// @vitest-environment jsdom
// Mod 页的「安装缺少的前置」：按补装计划排一个 install_mods 组合任务，逐个要求方按当前版本调 install_missing_dependencies，后端只补它缺的前置。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import type { DependencyRepairPlan, RepairTarget, SkipNoteDto } from "../ipc/mods";
import type { TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, resetRecorder, settle, startedStore } from "../test/launcher";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const GAME_DIR = "D:/Games/.minecraft";
const NOTE = "前置 Cloth Config 没有适配该实例的版本，未加入计划";
const NO_FIT: SkipNoteDto = { kind: "no_compatible_version", project: "Cloth Config" };

const IRIS: RepairTarget = { platform: "modrinth", project_id: "YL57xq9U", version_id: "iris-180", file_name: "iris-fabric-1.8.0.jar", title: "Iris", download_bytes: 2_048 };
/** 平台没给标题、也有前置没给大小的要求方：任务里写文件名去掉扩展名，大小按未知记。 */
const JEI: RepairTarget = { platform: "curseforge", project_id: "238222", version_id: "5101366", file_name: "jei-1.21.1-fabric-19.21.jar", title: null, download_bytes: null };

function repairPlan(targets: RepairTarget[]): DependencyRepairPlan {
  return { targets, items: [], skipped: [], unresolved: [] };
}

let store: LauncherStore;

const toastList = () => store.getState().toasts.map((t) => [t.tone, t.title, t.body]);
const installed = () => callsOf(ipc, "install_missing_dependencies").map((a) => [a.versionId, a.platform, a.projectId, a.modVersionId, a.step, a.gameDir]);

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_720_000_000_000);
  resetRecorder(ipc);
  bootOverrides(ipc);
  ipc.overrides.set("install_missing_dependencies", () => ({ skipped: [] }));
  store = await startedStore();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

describe("安装缺少的前置", () => {
  it("排一个组合任务：参数带 depRepair，每个要求方按当前版本各占一项；跑完逐项调 install_missing_dependencies（不走 install_mod）并按补装的口径通知", async () => {
    await store.actions.repairModDependencies("生存", repairPlan([IRIS, JEI]));

    const [task] = store.getState().tasks;
    expect([task.kind, task.spec.command, task.title, task.detail, task.instanceId]).toEqual(["mod", "install_mods", "安装缺少的前置", "为「生存」中 2 个 Mod 安装缺少的前置", "生存"]);
    expect(task.spec.args).toEqual({
      versionId: "生存",
      platform: "modrinth",
      projectId: "YL57xq9U",
      depRepair: true,
      items: [
        { platform: "modrinth", projectId: "YL57xq9U", modVersionId: "iris-180", title: "Iris", fileSize: 2_048 },
        { platform: "curseforge", projectId: "238222", modVersionId: "5101366", title: "jei-1.21.1-fabric-19.21", fileSize: null },
      ],
    });

    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(installed()).toEqual([
      ["生存", "modrinth", "YL57xq9U", "iris-180", 0, GAME_DIR],
      ["生存", "curseforge", "238222", "5101366", 1, GAME_DIR],
    ]);
    // install_mod 遇到要求方已换成别的版本会把它换回计划时的版本，补装不走它
    expect(callsOf(ipc, "install_mod")).toEqual([]);
    expect(toastList()).toContainEqual(["success", "「生存」缺少的前置已安装完成", undefined]);
  });

  it("计划里没有可重装的要求方时报错，不排任务", async () => {
    await expect(store.actions.repairModDependencies("生存", repairPlan([]))).rejects.toThrow("补装计划里没有可重装的要求方");
    expect(store.getState().tasks).toEqual([]);
    expect(callsOf(ipc, "install_missing_dependencies")).toEqual([]);
  });

  it("没有照办的前置：跑完时补一条 warning 并记进任务详情；中途失败时已装的几项照样说", async () => {
    ipc.overrides.set("install_missing_dependencies", () => ({ skipped: [NO_FIT] }));
    await store.actions.repairModDependencies("生存", repairPlan([IRIS]));
    await settle();
    expect(toastList()).toContainEqual(["warning", "「生存」有 1 个前置需要注意", NOTE]);
    expect(store.getState().tasks[0].detail).toContain(NOTE);

    ipc.overrides.set("install_missing_dependencies", (args) => {
      if (args.step === 1) throw new IpcError("mod_platform_failed", "CurseForge 请求失败: HTTP 503");
      return { skipped: [NO_FIT] };
    });
    await store.actions.repairModDependencies("创造", repairPlan([IRIS, JEI]));
    await settle();
    const failed = store.getState().tasks.find((t) => t.instanceId === "创造");
    expect(failed?.status).toBe("failed");
    expect(toastList()).toContainEqual(["warning", "「创造」有 1 个前置需要注意", NOTE]);
  });

  it("重启后恢复的补装任务没有入队时的上下文：按参数里的 depRepair 认出来，重试装完照补装的口径通知", async () => {
    store.stop();
    resetRecorder(ipc);
    const record: TaskRecordDto = {
      id: "task-old",
      kind: "mod",
      title: "安装缺少的前置",
      detail: "为「生存」中 1 个 Mod 安装缺少的前置",
      instance_id: "生存",
      status: "running",
      progress: 0.5,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: null,
      created_at: 1_719_000_000_000,
      finished_at: null,
      game_dir: GAME_DIR,
      spec: {
        command: "install_mods",
        args: {
          versionId: "生存",
          platform: "modrinth",
          projectId: "YL57xq9U",
          depRepair: true,
          items: [{ platform: "modrinth", projectId: "YL57xq9U", modVersionId: "iris-180", title: "Iris", fileSize: 2_048 }],
        },
      },
    };
    bootOverrides(ipc, { journal: [record] });
    ipc.overrides.set("install_missing_dependencies", () => ({ skipped: [] }));
    store = await startedStore();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["failed"]);

    store.actions.retryTask("task-old");
    await settle();
    expect(store.getState().tasks.map((t) => t.status)).toEqual(["done"]);
    expect(installed()).toEqual([["生存", "modrinth", "YL57xq9U", "iris-180", 0, GAME_DIR]]);
    const successes = toastList().filter(([tone]) => tone === "success");
    // 认成普通安装的话会写「已安装 Iris」
    expect(successes).toEqual([["success", "「生存」缺少的前置已安装完成", undefined]]);
  });
});
