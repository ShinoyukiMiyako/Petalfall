// @vitest-environment jsdom
// 入口的启动顺序：先读界面语言并定下来，再进首帧流程（这里换成替身，真的见 boot.test.tsx）。每条用例都在全新的模块表里
// 执行一遍入口，入口静态引到的模块里有谁提前求值了文案表，这里当场抛错。
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { boot as Boot } from "./boot";
import type { UiLanguage } from "./ipc/config";

const fakes = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string) => Promise<unknown>>(),
  boot: vi.fn<typeof Boot>(),
  installDevDiagnostics: vi.fn<() => void>(),
}));
vi.mock("./ipc/bridge", () => ({ inTauri: () => true, invoke: fakes.invoke }));
vi.mock("./boot", () => ({ boot: fakes.boot }));
vi.mock("./dev/diagnostics", () => ({ installDevDiagnostics: fakes.installDevDiagnostics }));

/** 进首帧流程那一刻的界面语言与 <html lang>。 */
let atBoot: { language: UiLanguage; lang: string } | null;

beforeEach(() => {
  vi.resetModules();
  for (const fake of Object.values(fakes)) fake.mockReset();
  atBoot = null;
  fakes.boot.mockImplementation(async () => {
    const { activeLanguage } = await import("./lib/i18n");
    atBoot = { language: activeLanguage(), lang: document.documentElement.lang };
  });
  document.documentElement.lang = "";
  document.body.innerHTML = '<div id="root"></div>';
});

afterEach(() => {
  document.documentElement.lang = "";
  document.body.innerHTML = "";
});

/** 执行入口，等它走完（开发诊断排在首帧流程之后装）。 */
async function runEntry(): Promise<void> {
  await import("./main");
  await vi.waitFor(() => expect(fakes.installDevDiagnostics).toHaveBeenCalledTimes(1));
}

it.each<UiLanguage>(["zh-CN", "en-US", "zh-TW"])("后端给 %s：只有简体中文有译文，界面语言定为 zh-CN、写到 <html lang>，再进首帧流程", async (stored) => {
  fakes.invoke.mockResolvedValue(stored);
  await runEntry();
  expect(fakes.invoke.mock.calls).toEqual([["get_ui_language"]]);
  expect(atBoot).toEqual({ language: "zh-CN", lang: "zh-CN" });
  expect(fakes.boot.mock.calls).toEqual([[document.getElementById("root"), null]]);
});

it("读不到界面语言：按简体中文进首帧流程，把原错误交给它", async () => {
  const failure = new Error("get_ui_language 没有应答");
  fakes.invoke.mockRejectedValue(failure);
  await runEntry();
  expect(atBoot).toEqual({ language: "zh-CN", lang: "zh-CN" });
  expect(fakes.boot).toHaveBeenCalledTimes(1);
  expect(fakes.boot.mock.calls[0]?.[1]).toBe(failure);
});
