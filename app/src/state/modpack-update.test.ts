// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RETRY_REPEATS_REASON, TASK_INTERRUPTED_CODE, TASK_TOAST } from "../copy/flows";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { ModpackSyncOutcomeDto, ModpackVersionDto, PackVersionRefDto } from "../ipc/modpack-sync";
import type { TaskRecordDto } from "../ipc/tasks";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { modpackHistoryEntryDto, modpackSyncStatusDto, modpackVersionDto } from "../test/modpack-update";
import { rollbackPreview } from "./queries/modpack";
import { resources, type ResourceResult } from "./resource";
import { installTask } from "./selectors";
import type { LauncherStore, ModpackUpdateSpec } from "./store";
import { retryRepeatsReason } from "./tasks";
import type { Toast } from "./toasts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_764_000_000_000;
const GAME_DIR = "D:/Games/.minecraft";
const ID = "生存";

const V641: PackVersionRefDto = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-09-01T08:00:00Z" };
const V650: PackVersionRefDto = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T08:00:00Z" };

const UPDATE: ModpackUpdateSpec = {
  instanceId: ID,
  packName: "Fabulously Optimized",
  fromVersion: "6.4.1",
  target: { versionId: "fo-650", versionNumber: "6.5.0" },
  planDigest: "digest-1",
  confirmed: ["content:mods/extra.jar"],
  choices: { restore_missing: [], keep_missing: ["config/sodium.json"], adopt_pack: [] },
};

function outcome(over: Partial<ModpackSyncOutcomeDto> = {}): ModpackSyncOutcomeDto {
  return { instance_id: ID, version: V650, history_id: "h-1", loader_changed: false, backup_ids: ["bk-641"], unlinked: [], ...over };
}

let instances: InstanceDto[];
let store: LauncherStore;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  resetRecorder(ipc);
  instances = [instanceDto(ID), instanceDto("创造")];
  bootOverrides(ipc);
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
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

function onlyTask() {
  const tasks = store.getState().tasks;
  if (tasks.length !== 1) throw new Error(`任务表里有 ${tasks.length} 个任务`);
  return tasks[0];
}

/** 订阅一个资源 key，返回它被请求的次数与退订函数：用来看动作有没有让它失效。 */
function watchFetches(key: string): { count: () => number; stop: () => void } {
  let n = 0;
  const stop = resources.subscribe(
    key,
    async () => {
      n += 1;
      return null;
    },
    () => undefined,
  );
  return { count: () => n, stop };
}

describe("入队", () => {
  it("更新：类别 modpack、挂在实例上，标题与详情里的整合包名、版本号已过滤，命令带上 taskId、gameDir 与确认过的计划", async () => {
    const pending = deferred<ModpackSyncOutcomeDto>();
    ipc.overrides.set("update_modpack", () => pending.promise);
    await store.actions.updateModpack({ ...UPDATE, packName: "Microsoft 优化包", fromVersion: null, target: { versionId: "fo-650", versionNumber: "6.5\u200B.0" } });
    await settle();
    const task = onlyTask();
    expect(task).toMatchObject({ kind: "modpack", title: "更新整合包 ＊＊＊＊＊＊＊＊＊ 优化包（作者写的名称）", detail: "版本未知 → 6.5.0 · 「生存」", instanceId: ID, status: "running" });
    expect(callsOf(ipc, "update_modpack")).toEqual([
      { taskId: `${task.id}#1`, gameDir: GAME_DIR, id: ID, versionId: "fo-650", planDigest: "digest-1", confirmed: ["content:mods/extra.jar"], choices: UPDATE.choices },
    ]);
    pending.resolve(outcome());
    await settle();
  });

  it("回到上一版：带 backupId 与 allowUnlisted；处理中断按 mode 定标题与详情的方向", async () => {
    ipc.overrides.set("rollback_modpack", () => new Promise(() => undefined));
    await store.actions.rollbackModpack({ instanceId: ID, packName: "Fabulously Optimized", fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: true });
    await settle();
    const rollback = onlyTask();
    expect(rollback).toMatchObject({ kind: "modpack", title: "回滚整合包 Fabulously Optimized", detail: "6.5.0 → 6.4.1 · 「生存」" });
    expect(callsOf(ipc, "rollback_modpack")).toEqual([{ taskId: `${rollback.id}#1`, gameDir: GAME_DIR, id: ID, backupId: "bk-641", allowUnlisted: true }]);

    ipc.overrides.set("finish_modpack_update", () => new Promise(() => undefined));
    await store.actions.finishModpackUpdate({ instanceId: "创造", packName: "Fabulously Optimized", mode: "complete", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" });
    await settle();
    const complete = store.getState().tasks.find((t) => t.instanceId === "创造");
    expect(complete).toMatchObject({ kind: "modpack", title: "继续整合包 Fabulously Optimized 中断的操作", detail: "6.4.1 → 6.5.0 · 「创造」" });
    expect(callsOf(ipc, "finish_modpack_update")).toEqual([{ taskId: `${complete?.id}#1`, gameDir: GAME_DIR, id: "创造", mode: "complete", pendingKind: "update" }]);
  });

  it("回到中断前的版本：详情从中断时的目标写回原来的版本", async () => {
    ipc.overrides.set("finish_modpack_update", () => new Promise(() => undefined));
    await store.actions.finishModpackUpdate({ instanceId: ID, packName: "Fabulously Optimized", mode: "revert", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: null });
    await settle();
    expect(onlyTask()).toMatchObject({ title: "回到整合包 Fabulously Optimized 中断前的版本", detail: "版本未知 → 6.4.1 · 「生存」" });
  });

  it("继续完成中断的改用配置：任务行与完成通知按改用配置说，详情只写一版", async () => {
    ipc.overrides.set("finish_modpack_update", () => outcome({ version: V641 }));
    await store.actions.finishModpackUpdate({ instanceId: ID, packName: "Fabulously Optimized", mode: "complete", pendingKind: "adopt", pendingFrom: "6.4.1", pendingTo: "6.4.1" });
    await settle();
    expect(onlyTask()).toMatchObject({ title: "改用整合包 Fabulously Optimized 的配置", detail: "6.4.1 · 「生存」", status: "done" });
    expect([lastToast().title, lastToast().body]).toEqual(["已改用整合包的配置", "「生存」已改用 6.4.1 中的配置"]);
  });

  it("回到中断的改用配置之前：任务行说回到改用之前，详情只写一版，完成通知不说成回滚；中断的种类记进命令参数", async () => {
    ipc.overrides.set("finish_modpack_update", () => outcome({ version: V641 }));
    await store.actions.finishModpackUpdate({ instanceId: ID, packName: "Fabulously Optimized", mode: "revert", pendingKind: "adopt", pendingFrom: "6.4.1", pendingTo: "6.4.1" });
    await settle();
    const task = onlyTask();
    expect(task).toMatchObject({ title: "回到改用整合包 Fabulously Optimized 的配置之前", detail: "6.4.1 · 「生存」", status: "done" });
    expect(callsOf(ipc, "finish_modpack_update")).toEqual([{ taskId: `${task.id}#1`, gameDir: GAME_DIR, id: ID, mode: "revert", pendingKind: "adopt" }]);
    expect([lastToast().title, lastToast().body]).toEqual(["已回到改用整合包的配置之前", "「生存」已恢复改用之前的配置"]);
  });

  it("同一实例同时只排一个：更新还在进行时再排回滚或处理中断，都不入队，提示的是已在队列里的那个更新", async () => {
    ipc.overrides.set("update_modpack", () => new Promise(() => undefined));
    await store.actions.updateModpack(UPDATE);
    await store.actions.rollbackModpack({ instanceId: ID, packName: "Fabulously Optimized", fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: false });
    await store.actions.finishModpackUpdate({ instanceId: ID, packName: "Fabulously Optimized", mode: "revert", pendingKind: "update", pendingFrom: "6.4.1", pendingTo: "6.5.0" });
    await settle();
    expect(store.getState().tasks.map((t) => t.spec.command)).toEqual(["update_modpack"]);
    // 文案相同的通知并成一条
    expect(store.getState().toasts.map((t) => [t.tone, t.title])).toEqual([["info", TASK_TOAST.duplicate("更新整合包 Fabulously Optimized").title]]);
  });

  it("进行中：实例按安装中派生、installTask 拿得到这个任务，不生占位实例", async () => {
    ipc.overrides.set("update_modpack", () => new Promise(() => undefined));
    await store.actions.updateModpack(UPDATE);
    await settle();
    const state = store.getState();
    expect(state.instances.map((i) => [i.id, i.placeholder])).toEqual([
      [ID, false],
      ["创造", false],
    ]);
    expect(state.instances.find((i) => i.id === ID)?.status).toBe("installing");
    expect(installTask(state, ID)?.id).toBe(onlyTask().id);
  });
});

describe("完成与失败", () => {
  it("更新完成：标题固定，正文里的版本号已过滤，有未处理的文件时接一句；「查看」跳到更新记录；实例列表重扫", async () => {
    ipc.overrides.set("update_modpack", () => outcome({ version: { ...V650, version_number: "6.5.0 aka.ms/abc" }, unlinked: ["config/a.toml", "mods/b.jar"] }));
    const listed = callsOf(ipc, "list_instances").length;
    await store.actions.updateModpack(UPDATE);
    await settle();
    expect(onlyTask().status).toBe("done");
    const toast = lastToast();
    expect([toast.tone, toast.title, toast.body]).toEqual(["success", "整合包已更新", "「生存」已更新到 已隐藏可疑内容。2 个文件与记录不一致，未做改动"]);
    expect(toast.action).toEqual({ label: TASK_TOAST.viewAction, to: { page: "instance", id: ID, tab: "overview", open: "modpack-history" } });
    expect(callsOf(ipc, "list_instances").length).toBeGreaterThan(listed);
    // 落地之后不再按安装中派生
    expect(store.getState().instances.find((i) => i.id === ID)?.status).toBe("ready");
  });

  it("回滚完成：标题「整合包已回滚」，版本号不知道时写「版本未知」", async () => {
    ipc.overrides.set("rollback_modpack", () => outcome({ version: { ...V641, version_number: null } }));
    await store.actions.rollbackModpack({ instanceId: ID, packName: "Fabulously Optimized", fromVersion: "6.5.0", toVersion: "6.4.1", backupId: "bk-641", allowUnlisted: false });
    await settle();
    expect([lastToast().title, lastToast().body]).toEqual(["整合包已回滚", "「生存」已回到 版本未知"]);
  });

  it.each([
    ["继续完成中断的回滚：算回滚", "complete", "rollback", V641, ["整合包已回滚", "「生存」已回到 6.4.1"]],
    ["中断的回滚回到中断前：算更新", "revert", "rollback", V650, ["整合包已更新", "「生存」已更新到 6.5.0"]],
    ["不知道中断的是哪种操作：不说成更新或回滚", "complete", "unknown", V650, ["已处理中断的整合包操作", "「生存」当前版本为 6.5.0"]],
    ["不知道中断的是哪种操作，回到中断前同样不分方向", "revert", "unknown", V641, ["已处理中断的整合包操作", "「生存」当前版本为 6.4.1"]],
  ] as const)("处理中断：%s", async (_name, mode, pendingKind, version, toast) => {
    ipc.overrides.set("finish_modpack_update", () => outcome({ version }));
    await store.actions.finishModpackUpdate({ instanceId: ID, packName: "Fabulously Optimized", mode, pendingKind, pendingFrom: "6.5.0", pendingTo: "6.4.1" });
    await settle();
    expect(onlyTask().status).toBe("done");
    expect([lastToast().title, lastToast().body]).toEqual(toast);
  });

  it("完成时让 Mod、内容、资源包与光影的可更新项、整合包状态、版本表、更新记录与新版本检查都失效", async () => {
    ipc.overrides.set("update_modpack", () => outcome());
    const keys = ["mods", "content", "pack-updates", "modpack-sync-status", "modpack-versions", "modpack-history", "modpack-update"].map((prefix) => `${prefix}:${ID}`);
    const watched = keys.map(watchFetches);
    await store.actions.updateModpack(UPDATE);
    await settle();
    expect(watched.map((w) => w.count())).toEqual(keys.map(() => 2));
    for (const w of watched) w.stop();
  });

  it("失败：计划已变的码不让原样重试；整合包状态与更新记录失效（中途停下会留下未完成的状态）", async () => {
    ipc.overrides.set("update_modpack", () => {
      throw new IpcError("modpack_sync_plan_changed", "整合包的内容在确认之后有变化，请重新查看更新内容", { digest: "digest-2", unconfirmed: [] });
    });
    const status = watchFetches(`modpack-sync-status:${ID}`);
    const history = watchFetches(`modpack-history:${ID}`);
    await store.actions.updateModpack(UPDATE);
    await settle();
    const task = onlyTask();
    expect(task).toMatchObject({ status: "failed", error: { code: "modpack_sync_plan_changed" } });
    expect(retryRepeatsReason(task)).toBe(RETRY_REPEATS_REASON);
    expect(store.actions.retryFailedTasks()).toBe(0);
    expect([status.count(), history.count()]).toEqual([2, 2]);
    status.stop();
    history.stop();
  });

  it.each([
    ["替换文件途中出错", new IpcError("io_error", "拒绝访问。 (os error 5)")],
    ["替换文件途中取消", new IpcError("cancelled", "已取消")],
  ])("%s：换掉的文件不撤回，Mod 列表、Mod 更新检查与资源、存档、资源包与光影的可更新项按盘上重读", async (_name, error) => {
    ipc.overrides.set("update_modpack", () => {
      throw error;
    });
    const keys = ["mods", "mod-updates", "content", "pack-updates"].map((prefix) => `${prefix}:${ID}`);
    const watched = keys.map(watchFetches);
    await store.actions.updateModpack(UPDATE);
    await settle();
    expect(onlyTask().status).toBe(error.code === "cancelled" ? "cancelled" : "failed");
    expect(watched.map((w) => w.count())).toEqual(keys.map(() => 2));
    for (const w of watched) w.stop();
  });
});

describe("重启与改名", () => {
  function interrupted(id: string, spec: TaskRecordDto["spec"]): TaskRecordDto {
    return {
      id,
      kind: "modpack",
      title: "回到整合包 Fabulously Optimized 中断前的版本",
      detail: "6.5.0 → 6.4.1 · 「生存」",
      instance_id: ID,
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
      spec,
    };
  }

  it("从任务日志恢复的收尾任务按命令与 mode 推出上下文：重试做完后按回滚通知，不生占位实例", async () => {
    store.stop();
    resetRecorder(ipc);
    bootOverrides(ipc, { journal: [interrupted("old-revert", { command: "finish_modpack_update", args: { id: ID, mode: "revert" } })] });
    ipc.overrides.set("list_instances", () => instances);
    store = await startedStore();
    expect(onlyTask()).toMatchObject({ status: "failed", error: { code: TASK_INTERRUPTED_CODE } });

    ipc.overrides.set("finish_modpack_update", () => outcome({ version: V641 }));
    store.actions.retryTask("old-revert");
    await settle();
    expect(store.getState().instances.some((i) => i.placeholder)).toBe(false);
    expect(onlyTask().status).toBe("done");
    expect([lastToast().title, lastToast().body]).toEqual(["整合包已回滚", "「生存」已回到 6.4.1"]);
  });

  it.each([
    ["complete", ["已改用整合包的配置", "「生存」已改用 6.4.1 中的配置"]],
    ["revert", ["已回到改用整合包的配置之前", "「生存」已恢复改用之前的配置"]],
  ] as const)("从任务日志恢复的改用配置收尾（%s）：按参数里中断的种类认出改用配置，通知不说成更新或回滚", async (mode, toast) => {
    store.stop();
    resetRecorder(ipc);
    bootOverrides(ipc, { journal: [interrupted("old-adopt", { command: "finish_modpack_update", args: { id: ID, mode, pendingKind: "adopt" } })] });
    ipc.overrides.set("list_instances", () => instances);
    store = await startedStore();

    ipc.overrides.set("finish_modpack_update", () => outcome({ version: V641 }));
    store.actions.retryTask("old-adopt");
    await settle();
    expect(onlyTask().status).toBe("done");
    expect([lastToast().title, lastToast().body]).toEqual(toast);
  });

  it.each([
    ["rollback", "complete", V641, ["整合包已回滚", "「生存」已回到 6.4.1"]],
    ["rollback", "revert", V650, ["整合包已更新", "「生存」已更新到 6.5.0"]],
    ["unknown", "complete", V650, ["已处理中断的整合包操作", "「生存」当前版本为 6.5.0"]],
  ] as const)("从任务日志恢复的收尾（中断的是 %s，%s）：按参数里中断的种类定方向", async (pendingKind, mode, version, toast) => {
    store.stop();
    resetRecorder(ipc);
    bootOverrides(ipc, { journal: [interrupted("old-finish", { command: "finish_modpack_update", args: { id: ID, mode, pendingKind } })] });
    ipc.overrides.set("list_instances", () => instances);
    store = await startedStore();

    ipc.overrides.set("finish_modpack_update", () => outcome({ version }));
    store.actions.retryTask("old-finish");
    await settle();
    expect(onlyTask().status).toBe("done");
    expect([lastToast().title, lastToast().body]).toEqual(toast);
  });

  it("改名后重试：命令参数与入队上下文都换成新名字，通知与「查看」指向新名字", async () => {
    let fail = true;
    ipc.overrides.set("update_modpack", () => {
      if (fail) throw new IpcError("network_failed", "请求 Modrinth 失败：连接超时", { network: "timeout" });
      return outcome({ instance_id: "新生存" });
    });
    await store.actions.updateModpack(UPDATE);
    await settle();
    expect(onlyTask().status).toBe("failed");

    ipc.overrides.set("rename_instance", () => ({ id: "新生存" }));
    ipc.overrides.set("get_sidebar_pins", () => []);
    instances = [instanceDto("新生存"), instanceDto("创造")];
    await store.actions.renameInstance(ID, "新生存");
    await settle();

    fail = false;
    store.actions.retryTask(onlyTask().id);
    await settle();
    expect(callsOf(ipc, "update_modpack").at(-1)).toMatchObject({ id: "新生存" });
    expect(lastToast().body).toBe("「新生存」已更新到 6.5.0");
    expect(lastToast().action).toEqual({ label: TASK_TOAST.viewAction, to: { page: "instance", id: "新生存", tab: "overview", open: "modpack-history" } });
  });
});

describe("回到上一版的预览", () => {
  const noop = () => undefined;
  const status = modpackSyncStatusDto({ current: V650, rollback_target: { backup_id: "bk-641", version: V641 } });
  const listed = (ids: string[]): ResourceResult<ModpackVersionDto[]> => ({
    status: "ready",
    data: ids.map((id) => modpackVersionDto({ version: { ...modpackVersionDto().version, version_id: id } })),
    error: null,
    refreshing: false,
    reload: noop,
    refresh: noop,
  });
  const history = [
    modpackHistoryEntryDto({ id: "h-old", kind: "update", backup_ids: ["bk-630"], updated: [] }),
    modpackHistoryEntryDto({ id: "h-new", kind: "update", backup_ids: ["bk-641"] }),
  ];

  it("来回两版与 backupId 取状态；上一版在版本表里为 listed；变旧的 Mod 数取留下这份备份的那条更新记录", () => {
    const preview = rollbackPreview(status, listed(["fo-650", "fo-641"]), history);
    expect(preview).toEqual({ from: V650, to: V641, backupId: "bk-641", listing: "listed", olderMods: history[1].updated.length });
    expect(preview?.olderMods).toBeGreaterThan(0);
  });

  it("上一版不在版本表里为 unlisted，取表失败为 unknown，还在读为 loading；找不到那条记录时不给变旧的个数", () => {
    expect(rollbackPreview(status, listed(["fo-650"]), [])).toMatchObject({ listing: "unlisted", olderMods: null });
    const failed: ResourceResult<ModpackVersionDto[]> = { status: "error", data: listed(["fo-641"]).data, error: new Error("连不上"), refreshing: false, reload: noop, refresh: noop };
    expect(rollbackPreview(status, failed, history)?.listing).toBe("unknown");
    const loading: ResourceResult<ModpackVersionDto[]> = { status: "loading", data: undefined, error: null, refreshing: false, reload: noop, refresh: noop };
    expect(rollbackPreview(status, loading, history)?.listing).toBe("loading");
  });

  it("没有可回的上一版时为 null", () => {
    expect(rollbackPreview(modpackSyncStatusDto({ rollback_target: null }), listed([]), history)).toBeNull();
  });
});

describe("跟随级别、清除备份与 Mod 改动", () => {
  it("设跟随级别与清除备份：命令参数、整合包状态失效；清除后通知", async () => {
    ipc.overrides.set("set_modpack_follow_level", () => null);
    ipc.overrides.set("clear_modpack_backups", () => ({ pack: [], player_bytes: 0, total_bytes: 0 }));
    const status = watchFetches(`modpack-sync-status:${ID}`);
    await store.actions.setModpackFollow(ID, "none");
    await store.actions.clearModpackBackups(ID);
    await settle();
    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([{ id: ID, level: "none" }]);
    expect(callsOf(ipc, "clear_modpack_backups")).toEqual([{ id: ID, which: "all" }]);
    expect(status.count()).toBe(3);
    expect([lastToast().tone, lastToast().title]).toEqual(["success", "已清除整合包备份"]);
    status.stop();
  });

  it("Mod 页移除 Mod 之后整合包状态失效：整合包带来的 Mod 有没有被单独改过要重读", async () => {
    ipc.overrides.set("remove_mod", () => null);
    const status = watchFetches(`modpack-sync-status:${ID}`);
    await store.actions.removeMod(ID, "sodium.jar", "Sodium");
    await settle();
    expect(status.count()).toBe(2);
    status.stop();
  });
});
