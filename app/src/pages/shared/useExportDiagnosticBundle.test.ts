// @vitest-environment jsdom
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../../ipc/errors";
import { APP_NAME_EN } from "../../lib/app-info";
import { render, type Rendered } from "../../test/dom";
import { diagnosticBundleFileName, useExportDiagnosticBundle } from "./useExportDiagnosticBundle";

const stubs = vi.hoisted(() => ({
  saveFile: vi.fn<(target: unknown, defaultName: string) => Promise<string | null>>(),
  exportDiagnosticBundle: vi.fn<(instanceId: string | null, dest: string) => Promise<void>>(),
  toast: vi.fn(),
}));
vi.mock("../../shell/shell", () => ({ useShell: () => ({ saveFile: stubs.saveFile }) }));
vi.mock("../../state/launcher", () => ({
  useLauncherActions: () => ({ exportDiagnosticBundle: stubs.exportDiagnosticBundle, toast: stubs.toast }),
}));

const NOW = new Date(2026, 0, 5, 3, 4, 9);
const DIALOG = { title: "导出诊断包", filter: { name: "诊断包（*.zip）", extensions: ["zip"] } };

let view: Rendered | undefined;
let hook: ReturnType<typeof useExportDiagnosticBundle>;

function Probe() {
  hook = useExportDiagnosticBundle();
  return null;
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
  stubs.saveFile.mockReset();
  stubs.exportDiagnosticBundle.mockReset();
  stubs.toast.mockReset();
  // 失败经统一错误处理时会写控制台
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  view = render(createElement(Probe));
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
});

describe("诊断包默认文件名", () => {
  it("带实例时实例 id 在 diagnostics 之后，不选实例时没有这一段；时间按本地时间补零", () => {
    expect(diagnosticBundleFileName("樱花生存", NOW)).toBe(`${APP_NAME_EN}-diagnostics-樱花生存-20260105-030409.zip`);
    expect(diagnosticBundleFileName(null, NOW)).toBe(`${APP_NAME_EN}-diagnostics-20260105-030409.zip`);
    expect(diagnosticBundleFileName(null, new Date(2026, 11, 31, 23, 59, 58))).toBe(`${APP_NAME_EN}-diagnostics-20261231-235958.zip`);
  });
});

describe("导出诊断包的入口流程", () => {
  it("在保存对话框里取消时不导出，也不进入忙碌", async () => {
    stubs.saveFile.mockResolvedValueOnce(null);
    await act(() => hook.start("樱花生存"));
    expect(stubs.saveFile.mock.calls).toEqual([[DIALOG, `${APP_NAME_EN}-diagnostics-樱花生存-20260105-030409.zip`]]);
    expect(stubs.exportDiagnosticBundle).not.toHaveBeenCalled();
    expect(hook.busy).toBe(false);
  });

  it("选定位置后按实例 id 与路径导出，导出期间忙碌，结束后恢复", async () => {
    let finish: () => void = () => undefined;
    stubs.saveFile.mockResolvedValueOnce("D:\\分享\\诊断.zip");
    stubs.exportDiagnosticBundle.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        finish = () => resolve();
      }),
    );
    let started: Promise<void> = Promise.resolve();
    await act(async () => {
      started = hook.start(null);
    });
    expect(stubs.saveFile.mock.calls).toEqual([[DIALOG, `${APP_NAME_EN}-diagnostics-20260105-030409.zip`]]);
    expect(stubs.exportDiagnosticBundle.mock.calls).toEqual([[null, "D:\\分享\\诊断.zip"]]);
    expect(hook.busy).toBe(true);
    await act(async () => {
      finish();
      await started;
    });
    expect(hook.busy).toBe(false);
    expect(stubs.toast).not.toHaveBeenCalled();
  });

  it("导出失败时经统一错误处理报「无法导出诊断包」加后端原文，start 不抛出", async () => {
    stubs.saveFile.mockResolvedValueOnce("D:\\分享\\诊断.zip");
    stubs.exportDiagnosticBundle.mockRejectedValueOnce(new IpcError("io_error", "文件 IO 失败: D:\\分享\\诊断.zip"));
    await act(() => hook.start("樱花生存"));
    expect(stubs.exportDiagnosticBundle.mock.calls).toEqual([["樱花生存", "D:\\分享\\诊断.zip"]]);
    expect(stubs.toast.mock.calls).toEqual([["error", "无法导出诊断包", "文件 IO 失败: D:\\分享\\诊断.zip"]]);
    expect(hook.busy).toBe(false);
  });

  it("保存对话框打不开时同样报「无法导出诊断包」，不导出", async () => {
    stubs.saveFile.mockRejectedValueOnce(new Error("对话框不可用"));
    await act(() => hook.start(null));
    expect(stubs.exportDiagnosticBundle).not.toHaveBeenCalled();
    expect(stubs.toast.mock.calls.map((call: unknown[]) => call.slice(0, 2))).toEqual([["error", "无法导出诊断包"]]);
  });
});
