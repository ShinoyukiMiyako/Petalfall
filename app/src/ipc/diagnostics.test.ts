import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { exportDiagnosticBundle, lastCrash, lastLaunchLog, launchLog, listLaunchLogs, logDiagnostic, revealLaunchLog } from "./diagnostics";
import { IpcError } from "./errors";
import { revealInFolder } from "./instances";
import { resetMocks } from "./mock";
import { clearMockEventListeners } from "./mock/events";
import { mockDiagnosticLog } from "./mock/handlers/diagnostics";
import { mockRevealedPaths } from "./mock/handlers/instances";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  vi.clearAllMocks();
  resetMocks();
  clearMockEventListeners();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

async function rejection(promise: Promise<unknown>): Promise<IpcError> {
  const error = await promise.then(
    () => {
      throw new Error("应被拒绝");
    },
    (e: unknown) => e,
  );
  expect(error).toBeInstanceOf(IpcError);
  return error as IpcError;
}

describe("诊断 mock", () => {
  it("没启动过的实例没有崩溃报告与启动日志", async () => {
    expect(await lastCrash("1.21")).toBeNull();
    expect(await lastLaunchLog("1.21")).toBeNull();
  });

  it("诊断日志：四个级别照记，其余级别 invalid_argument，fields 不是对象是参数错误", async () => {
    await logDiagnostic("warn", "花瓣降级到静态层", { fps: 24, reason: "frame_budget" });
    await logDiagnostic("debug", "材质回落", {});
    expect(mockDiagnosticLog()).toEqual([
      { level: "warn", message: "花瓣降级到静态层", fields: { fps: 24, reason: "frame_budget" } },
      { level: "debug", message: "材质回落", fields: {} },
    ]);
    const bad = await rejection(logDiagnostic("loud" as never, "x", {}));
    expect(bad.code).toBe("invalid_argument");
    expect(bad.detail).toEqual({ level: "loud" });
    const notObject = await rejection(logDiagnostic("info", "x", [] as never));
    expect(notObject.code).toBe("unknown");
    expect(mockDiagnosticLog()).toHaveLength(2);
  });

  it("导出诊断包：dest 不是绝对路径或不是 .zip 时 invalid_argument，原文与后端一致", async () => {
    const relative = await rejection(exportDiagnosticBundle(null, "诊断包.zip"));
    expect([relative.code, relative.message, relative.detail]).toEqual([
      "invalid_argument",
      "导出位置须是绝对路径：诊断包.zip",
      { field: "dest", reason: "not_absolute" },
    ]);
    const notZip = await rejection(exportDiagnosticBundle(null, "D:\\分享\\诊断包.txt"));
    expect([notZip.code, notZip.message, notZip.detail]).toEqual([
      "invalid_argument",
      "导出文件须是 .zip：D:\\分享\\诊断包.txt",
      { field: "dest", reason: "not_zip" },
    ]);
  });

  it("导出诊断包：实例不存在时 version_not_installed，versionId 不是字符串或 null 是参数错误", async () => {
    expect((await rejection(exportDiagnosticBundle("不存在的实例", "D:\\分享\\诊断包.zip"))).code).toBe("version_not_installed");
    expect((await rejection(exportDiagnosticBundle(undefined as never, "D:\\分享\\诊断包.zip"))).code).toBe("unknown");
  });

  it("导出诊断包成功后，「打开所在文件夹」能定位写成的文件", async () => {
    const dest = "D:\\分享\\诊断包-樱花生存.ZIP";
    await expect(revealInFolder(dest)).rejects.toBeInstanceOf(IpcError);
    expect(await exportDiagnosticBundle("樱花生存", dest)).toEqual({ path: dest, size_bytes: 2_516_582, skipped: [] });
    const launcherOnly = "\\\\nas\\共享\\诊断包.zip";
    expect(await exportDiagnosticBundle(null, launcherOnly)).toEqual({ path: launcherOnly, size_bytes: 2_516_582, skipped: [] });
    await revealInFolder(dest);
    await revealInFolder(launcherOnly);
    expect(mockRevealedPaths).toEqual([dest, launcherOnly]);
  });
});

describe("Tauri 窗口里", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  it("参数键与 Rust 形参的 camelCase 一致", async () => {
    for (let i = 0; i < 7; i++) vi.mocked(tauriInvoke).mockResolvedValueOnce(null);
    await lastCrash("1.21");
    await lastLaunchLog("1.21");
    await listLaunchLogs("1.21");
    await launchLog("1.21", 1_000);
    await revealLaunchLog("1.21", 1_000);
    await revealLaunchLog("1.21", null);
    await logDiagnostic("info", "m", { k: 1 });
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["last_crash", { versionId: "1.21" }],
      ["last_launch_log", { versionId: "1.21" }],
      ["list_launch_logs", { versionId: "1.21" }],
      ["launch_log", { versionId: "1.21", startedAt: 1_000 }],
      ["reveal_launch_log", { versionId: "1.21", startedAt: 1_000 }],
      ["reveal_launch_log", { versionId: "1.21", startedAt: null }],
      ["log_diagnostic", { level: "info", message: "m", fields: { k: 1 } }],
    ]);
  });

  it("导出诊断包的参数键是 versionId 与 dest，不选实例时 versionId 为 null", async () => {
    for (let i = 0; i < 2; i++) vi.mocked(tauriInvoke).mockResolvedValueOnce({ path: "D:\\a.zip", size_bytes: 1, skipped: [] });
    await exportDiagnosticBundle("1.21", "D:\\a.zip");
    await exportDiagnosticBundle(null, "D:\\b.zip");
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["export_diagnostic_bundle", { versionId: "1.21", dest: "D:\\a.zip" }],
      ["export_diagnostic_bundle", { versionId: null, dest: "D:\\b.zip" }],
    ]);
  });
});
