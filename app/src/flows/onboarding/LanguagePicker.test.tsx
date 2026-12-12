// @vitest-environment jsdom
// @module-tag heavy-page
// 第一步页头的界面语言下拉。可选的语言与「重新加载界面」换成替身：下拉出不出现、选了之后重不重新加载，不看译文放开了几种。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { UiLanguage } from "../../ipc/config";
import type { RepairResultDto } from "../../ipc/instances";
import { resetMocks } from "../../ipc/mock";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { focusByKeyboard, render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle } from "../../test/launcher";
import OnboardingFlow from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const offered = vi.hoisted((): { languages: UiLanguage[] } => ({ languages: [] }));
vi.mock("../../domain/ui-language", () => ({
  get OFFERED_LANGUAGES() {
    return offered.languages;
  },
  isTranslated: () => true,
  textLanguage: (language: UiLanguage) => language,
}));

const reloadUi = vi.hoisted(() => vi.fn());
vi.mock("../../state/ui-reload", async (orig) => ({ ...(await orig<typeof import("../../state/ui-reload")>()), reloadUi }));

let launcher: LauncherApi;

function Harness() {
  launcher = useLauncher();
  return launcher.state.firstRun === true ? <OnboardingFlow /> : null;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount() {
  render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Harness />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

const live = <E extends HTMLElement = HTMLElement>(selector: string): E[] => [...document.querySelectorAll<E>(selector)].filter((el) => el.closest("[inert]") === null);
const pickers = () => live<HTMLButtonElement>('button[aria-label="界面语言"]');
const buttons = (name: string) => live<HTMLButtonElement>("button").filter((b) => b.textContent === name);

const click = async (el: HTMLElement | undefined) => {
  if (el === undefined) throw new Error("要点的元素不在");
  act(() => el.click());
  await flush();
};

async function pick(name: string) {
  await click(pickers()[0]);
  await click(live('[role="option"]').find((o) => o.textContent === name));
}

beforeEach(() => {
  vi.useFakeTimers();
  resetMocks();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  offered.languages = ["zh-CN", "en-US"];
  reloadUi.mockClear();
  let config = configDto();
  bootOverrides(ipc, { firstRun: true, instances: [instanceDto("生存")] });
  ipc.overrides.set("get_config", () => config);
  ipc.overrides.set("update_config", (args) => {
    if (args.language !== undefined) config = { ...config, language: args.language as UiLanguage };
    return null;
  });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

afterEach(() => {
  document.documentElement.removeAttribute("data-sk-mode");
  document.documentElement.removeAttribute("data-sk-accent");
  vi.unstubAllGlobals();
});

describe("首次启动向导：第一步的界面语言下拉", () => {
  it("只有一种可选语言时不出现", async () => {
    offered.languages = ["zh-CN"];
    await mount();
    expect(document.querySelector("h1")?.textContent).toBe("游戏文件的存放位置");
    expect(pickers()).toEqual([]);
  });

  it("各语言用自称列出；选了就写进配置，写完重新加载界面", async () => {
    await mount();
    expect(pickers().map((b) => b.textContent)).toEqual(["简体中文"]);
    await click(pickers()[0]);
    expect(live('[role="option"]').map((o) => o.textContent)).toEqual(["简体中文", "English"]);
    await click(live('[role="option"]')[1]);
    expect(callsOf(ipc, "update_config")).toEqual([{ language: "en-US" }]);
    expect(reloadUi).toHaveBeenCalledTimes(1);
  });

  it("写不进配置：不重新加载，下拉回到原来的语言，通知写明没保存的是哪一项", async () => {
    await mount();
    ipc.overrides.set("update_config", () => {
      throw { code: "io", message: "磁盘已满" };
    });
    await pick("English");
    expect(reloadUi).not.toHaveBeenCalled();
    expect(pickers().map((b) => b.textContent)).toEqual(["简体中文"]);
    expect(launcher.state.toasts.map((t) => [t.title, t.body])).toEqual([["无法保存「界面语言」", "磁盘已满"]]);
  });

  it("有任务在进行：选了只记下，说明与禁用的「重新加载」写出原因；任务结束后按它才重新加载", async () => {
    const repairing = deferred<RepairResultDto>();
    ipc.overrides.set("repair_instance", () => repairing.promise);
    await mount();
    await act(async () => {
      await launcher.actions.repairInstance("生存");
      await settle(20);
    });
    expect(launcher.state.tasks.map((t) => t.status)).toEqual(["running"]);

    await pick("English");
    expect(callsOf(ipc, "update_config")).toEqual([{ language: "en-US" }]);
    expect(reloadUi).not.toHaveBeenCalled();
    expect(pickers().map((b) => b.textContent)).toEqual(["English"]);
    expect(document.body.textContent).toContain("更改将在重新加载界面后生效");
    const [reload] = buttons("重新加载");
    expect(reload.getAttribute("aria-disabled")).toBe("true");
    focusByKeyboard(reload);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain("下载任务进行中，暂时无法重新加载");

    await act(async () => {
      repairing.resolve({ reinstalled: false, libraries: 0, assets: 0, natives: 0, missing_assets: undefined });
      await settle(20);
    });
    await click(buttons("重新加载")[0]);
    expect(reloadUi).toHaveBeenCalledTimes(1);
  });

  it("离开过第一步再回来：不再给选，这时重新加载会直接进主界面、跳过后面几步", async () => {
    await mount();
    await click(live('button[data-face="next"]')[0]);
    expect(callsOf(ipc, "complete_first_run")).toHaveLength(1);
    await click(buttons("上一步")[0]);
    expect(live("h1").map((h) => h.textContent)).toEqual(["游戏文件的存放位置"]);
    expect(pickers()).toEqual([]);
  });
});
