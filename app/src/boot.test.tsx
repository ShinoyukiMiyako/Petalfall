// @vitest-environment jsdom
// @module-tag heavy-page
// 首帧流程的失败路径：入口没读到界面语言时直接画启动失败页。
import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { boot } from "./boot";
import { BOOT_FAILURE_COPY } from "./copy/flows";
import { IpcError } from "./ipc/errors";
import { stubMatchMedia } from "./test/dom";
import type { IpcRecorder } from "./test/fake-bridge";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("./ipc/bridge", async (orig) => (await import("./test/fake-bridge")).fakeBridge(await orig(), ipc));

afterEach(() => {
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

it("没读到界面语言：画启动失败页、带上原错误，不再读外观与须知", async () => {
  const logged = vi.spyOn(console, "error").mockImplementation(() => undefined);
  stubMatchMedia(false);
  const container = document.body.appendChild(document.createElement("div"));
  const error = new IpcError("internal", "后端没有应答");
  await act(() => boot(container, error));
  expect(container.querySelector('[role="alert"] h1')?.textContent).toBe(BOOT_FAILURE_COPY.failed.title);
  expect(container.querySelector('[role="alert"] pre')?.textContent).toContain("IpcError: 后端没有应答");
  expect(logged).toHaveBeenCalledWith("启动失败", error);
  expect(ipc.calls).toEqual([]);
});
