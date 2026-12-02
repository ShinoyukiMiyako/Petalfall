// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CORE_EVENT } from "../../ipc/tasks";
import type { IpcRecorder } from "../../test/fake-bridge";
import { callsOf, deferred, emit, resetRecorder } from "../../test/launcher";
import { UPDATER_PORT } from "./port";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const update = { version: "0.2.0", current_version: "0.1.0", notes: null, date: null };

function download(taskId: string, bytes: number, totalBytes: number | null) {
  return { kind: "download", task_id: taskId, total: 1, finished: 0, bytes, total_bytes: totalBytes, speed: 0 };
}

function source(taskId: string, index: number, count: number, name: string) {
  return { kind: "source", task_id: taskId, index, count, name };
}

beforeEach(() => {
  resetRecorder(ipc);
});

describe("启动器更新命令", () => {
  it("下载进度只收同一 taskId 的下载事件，下载结束即退订", async () => {
    const pending = deferred<typeof update>();
    ipc.overrides.set("download_update", () => pending.promise);
    const seen: [number, number | null][] = [];
    const done = UPDATER_PORT.download("launcher-update-1", (bytes, total) => seen.push([bytes, total]), () => undefined);
    await vi.waitFor(() => expect(callsOf(ipc, "download_update")).toEqual([{ taskId: "launcher-update-1" }]));

    emit(CORE_EVENT, download("launcher-update-1", 0, 1200));
    emit(CORE_EVENT, download("install-生存#1", 500, 9000));
    emit(CORE_EVENT, { kind: "stage", task_id: "launcher-update-1", message: "正在校验签名" });
    emit(CORE_EVENT, download("launcher-update-1", 1200, 1200));
    pending.resolve(update);
    expect(await done).toEqual(update);

    emit(CORE_EVENT, download("launcher-update-1", 1200, 1200));
    expect(seen).toEqual([
      [0, 1200],
      [1200, 1200],
    ]);
  });

  it("下载失败照常抛出原错误，并且同样退订", async () => {
    ipc.overrides.set("download_update", () => {
      throw Object.assign(new Error("签名不符"), { code: "update_signature_invalid" });
    });
    const seen: number[] = [];
    await expect(UPDATER_PORT.download("launcher-update-2", (bytes) => seen.push(bytes), (s) => seen.push(s.index))).rejects.toMatchObject({ code: "update_signature_invalid" });
    emit(CORE_EVENT, download("launcher-update-2", 10, null));
    emit(CORE_EVENT, source("launcher-update-2", 1, 4, "hk"));
    expect(seen).toEqual([]);
  });

  it("换源只收同一 taskId 的换源事件，按到达顺序与进度交错转给调用方，下载结束即退订", async () => {
    const pending = deferred<typeof update>();
    ipc.overrides.set("download_update", () => pending.promise);
    const seen: unknown[] = [];
    const done = UPDATER_PORT.download(
      "launcher-update-4",
      (bytes) => seen.push(bytes),
      (s) => seen.push(s),
    );
    await vi.waitFor(() => expect(callsOf(ipc, "download_update")).toEqual([{ taskId: "launcher-update-4" }]));

    emit(CORE_EVENT, source("launcher-update-4", 0, 4, "cn"));
    emit(CORE_EVENT, download("launcher-update-4", 700, 1200));
    emit(CORE_EVENT, source("install-生存#1", 3, 4, "github"));
    emit(CORE_EVENT, source("launcher-update-4", 1, 4, "hk"));
    emit(CORE_EVENT, download("launcher-update-4", 100, 1200));
    pending.resolve(update);
    await done;

    emit(CORE_EVENT, source("launcher-update-4", 2, 4, "global"));
    expect(seen).toEqual([{ index: 0, count: 4, name: "cn" }, 700, { index: 1, count: 4, name: "hk" }, 100]);
  });

  it("检查、取消、安装、退出时安装与改更新通道各调一次对应命令", async () => {
    const info = { current_version: "0.1.0", supported: true, unsupported_reason: null, package_channel: "stable", preference: "beta", relation: "following", available: null, channel_heads: [], refused: [], downloaded_version: null, downloaded_channel: null, downloaded_intent: null, install_on_exit: false };
    ipc.overrides.set("check_update", () => update);
    ipc.overrides.set("cancel_task", () => false);
    ipc.overrides.set("install_update", () => null);
    ipc.overrides.set("set_install_on_exit", () => null);
    ipc.overrides.set("set_update_channel", () => info);
    await expect(UPDATER_PORT.check()).resolves.toEqual(update);
    await UPDATER_PORT.cancel("launcher-update-3");
    await UPDATER_PORT.install();
    await UPDATER_PORT.setInstallOnExit(true);
    await expect(UPDATER_PORT.setChannel("beta")).resolves.toEqual(info);
    expect(ipc.calls.map((c) => [c.cmd, c.args])).toEqual([
      ["check_update", {}],
      ["cancel_task", { taskId: "launcher-update-3" }],
      ["install_update", {}],
      ["set_install_on_exit", { enabled: true }],
      ["set_update_channel", { channel: "beta" }],
    ]);
  });

  it("立即切换：判定、下载与取消各调对应命令，下载带上任务号与核对的版本，进度与换源只收同一 taskId 的事件，结束即退订", async () => {
    const target = { ...update, version: "0.1.0-beta.4", channel: "beta", switch: true };
    const preparation = { judgment: { target_channel: "beta", state: "ready", version: "0.1.0-beta.4", date: null }, candidate: target };
    const info = { current_version: "0.1.0-dev.9", supported: true, unsupported_reason: null, package_channel: "dev", preference: "beta", relation: "waiting", available: null, channel_heads: [], refused: [], downloaded_version: null, downloaded_channel: null, downloaded_intent: null, install_on_exit: false, switch: null };
    const pending = deferred<typeof target>();
    ipc.overrides.set("prepare_channel_switch", () => preparation);
    ipc.overrides.set("download_channel_switch", () => pending.promise);
    ipc.overrides.set("cancel_channel_switch", () => info);

    await expect(UPDATER_PORT.prepareSwitch()).resolves.toEqual(preparation);
    const seen: unknown[] = [];
    const done = UPDATER_PORT.downloadSwitch(
      "launcher-update-5",
      "0.1.0-beta.4",
      (bytes) => seen.push(bytes),
      (s) => seen.push(s),
    );
    await vi.waitFor(() => expect(callsOf(ipc, "download_channel_switch")).toEqual([{ taskId: "launcher-update-5", expectedVersion: "0.1.0-beta.4" }]));
    emit(CORE_EVENT, source("launcher-update-5", 0, 2, "hk"));
    emit(CORE_EVENT, download("launcher-update-5", 600, 1200));
    emit(CORE_EVENT, download("launcher-update-6", 900, 1200));
    pending.resolve(target);
    expect(await done).toEqual(target);
    emit(CORE_EVENT, download("launcher-update-5", 1200, 1200));
    expect(seen).toEqual([{ index: 0, count: 2, name: "hk" }, 600]);

    await expect(UPDATER_PORT.cancelSwitch()).resolves.toEqual(info);
    expect(ipc.calls.map((c) => c.cmd)).toEqual(["prepare_channel_switch", "download_channel_switch", "cancel_channel_switch"]);
    expect(callsOf(ipc, "prepare_channel_switch")).toEqual([{}]);
    expect(callsOf(ipc, "cancel_channel_switch")).toEqual([{}]);
  });

  it("改更新通道的错误原样抛出", async () => {
    ipc.overrides.set("set_update_channel", () => {
      throw Object.assign(new Error("已有更新包正在下载或安装，请等待完成"), { code: "update_busy" });
    });
    await expect(UPDATER_PORT.setChannel("dev")).rejects.toMatchObject({ code: "update_busy" });
  });
});
