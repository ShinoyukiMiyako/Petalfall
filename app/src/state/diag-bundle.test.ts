// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DiagnosticBundleDto } from "../ipc/diagnostics";
import { IpcError } from "../ipc/errors";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, resetRecorder, startedStore } from "../test/launcher";
import type { LauncherStore } from "./store";
import type { Toast } from "./toasts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const DEST = "D:\\分享\\诊断包-生存-20261202-153000.zip";

let store: LauncherStore;

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  bootOverrides(ipc);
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

function bundle(skipped: string[]): DiagnosticBundleDto {
  return { path: DEST, size_bytes: 2_516_582, skipped };
}

describe("导出诊断包", () => {
  it("成功后发通知：正文是路径，「打开所在文件夹」定位写成的文件", async () => {
    ipc.overrides.set("export_diagnostic_bundle", () => bundle([]));
    ipc.overrides.set("reveal_in_folder", () => null);
    await store.actions.exportDiagnosticBundle("生存", DEST);
    expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: "生存", dest: DEST }]);
    const toast = lastToast();
    expect([toast.tone, toast.title, toast.body, toast.action?.label]).toEqual(["success", "已导出诊断包", DEST, "打开所在文件夹"]);
    const action = toast.action;
    if (action === undefined || !("run" in action)) throw new Error("通知没有命令类动作");
    expect(action.errorTitle).toBe("无法打开导出文件所在的文件夹");
    await action.run();
    expect(callsOf(ipc, "reveal_in_folder")).toEqual([{ path: DEST }]);
  });

  it("有未收入的项时正文改说几项未能收入、原因在 summary.txt", async () => {
    ipc.overrides.set("export_diagnostic_bundle", () => bundle(["launcher/logs：系统找不到指定的路径。 (os error 3)", "instance/session-logs：拒绝访问。 (os error 5)"]));
    await store.actions.exportDiagnosticBundle(null, DEST);
    expect(callsOf(ipc, "export_diagnostic_bundle")).toEqual([{ versionId: null, dest: DEST }]);
    expect([lastToast().title, lastToast().body]).toEqual(["已导出诊断包", "有 2 项未能收入，原因见包内的 summary.txt"]);
  });

  it("失败原样抛出，不发成功通知", async () => {
    const refused = new IpcError("version_not_installed", "本地未安装版本 生存", { id: "生存" });
    ipc.overrides.set("export_diagnostic_bundle", () => {
      throw refused;
    });
    const before = store.getState().toasts.length;
    await expect(store.actions.exportDiagnosticBundle("生存", DEST)).rejects.toBe(refused);
    expect(store.getState().toasts.slice(before).map((t) => t.title)).not.toContain("已导出诊断包");
  });
});
