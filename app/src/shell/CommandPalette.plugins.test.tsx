// @vitest-environment jsdom
// @module-tag heavy-page
// 命令面板的插件组：只列可运行插件的命令；带代码的交给插件运行时，纯声明的打开网址先确认；面板关着时不读插件概览。
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { PLUGIN_COPY } from "../copy/plugins";
import { PALETTE_COPY } from "../copy/shell";
import { IpcError } from "../ipc/errors";
import { PLUGIN_EVENT, type PluginOverviewDto, type PluginSummaryDto } from "../ipc/plugins";
import { DEFAULT_APPEARANCE, AppearanceProvider } from "../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, keydown, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, emit, instanceDto, resetRecorder, settle } from "../test/launcher";
import { CONFIRM_CANCEL_LABEL } from "../ui/ConfirmDialog";
import { ChromeProvider, type ChromeApi } from "./chrome";
import { CommandPalette } from "./CommandPalette";
import { OverlayRoot } from "./overlay";
import { ShellProvider, useShell, type ShellApi } from "./shell";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const BOARD_URL = "https://www.example.net/notice/archive?board=main&page=1";

function plugin(overrides: Partial<PluginSummaryDto>): PluginSummaryDto {
  return {
    id: "net.example.server-board",
    name: "服务器公告板",
    description: "在实例页显示服务器的公告。",
    version: "1.2.0",
    previous_version: null,
    source: "index",
    publisher_fingerprint: null,
    license: "MIT",
    repository: null,
    enabled: true,
    status: "ok",
    has_icon: false,
    has_code: true,
    permissions: [],
    pending_update: null,
    update_available: null,
    commands: [],
    panels: [],
    settings: [],
    settings_values: {},
    ...overrides,
  };
}

const BOARD = plugin({
  commands: [
    { id: "refresh", title: "刷新服务器公告", keywords: ["gonggao"], open_url: null },
    { id: "open-site", title: "打开服务器网站", keywords: ["site"], open_url: BOARD_URL },
  ],
});
/** 多次出错被宿主停用：命令不进面板。 */
const CRASHED = plugin({ id: "net.example.mod-list-export", name: "Mod 清单导出", status: "crashed", commands: [{ id: "export", title: "导出 Mod 清单", keywords: ["qingdan"], open_url: null }] });

function overview(plugins: PluginSummaryDto[]): PluginOverviewDto {
  return { available: true, system_enabled: true, developer_mode: false, api_level: 1, experimental: true, registry_recovered: false, runtime_off: false, index_updated_at: null, plugins };
}

let view: Rendered | undefined;
let shell: ShellApi;
let launcher: LauncherApi;
const chrome: ChromeApi = { scrollContentToTop: vi.fn(), focusContent: vi.fn() };

function Probe() {
  shell = useShell();
  launcher = useLauncher();
  return null;
}

const flush = () =>
  act(async () => {
    await settle();
  });

async function mount() {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <ChromeProvider value={chrome}>
            <Probe />
            <CommandPalette />
            <OverlayRoot />
          </ChromeProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

async function openPalette(query = "") {
  act(() => shell.openPalette(query));
  await flush();
}

/** 在场面板的输入框。假定时器下帧不走，关掉的面板一直停在退场途中（带 data-exiting），不能拿它的。 */
const input = () => {
  const el = [...document.querySelectorAll<HTMLInputElement>("[role='combobox']")].find((c) => c.closest("[data-exiting]") === null);
  if (el === undefined) throw new Error("命令面板没有打开");
  return el;
};
function type(value: string) {
  const el = input();
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (setter === undefined) throw new Error("取不到 value 的 setter");
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const groupLabels = () => [...document.querySelectorAll<HTMLElement>("[role='listbox'] [role='group']")].map((g) => g.getAttribute("aria-label"));
const pluginOptions = () => {
  const group = document.querySelector<HTMLElement>(`[role='listbox'] [role='group'][aria-label='${PALETTE_COPY.groups.plugin}']`);
  return group === null ? [] : [...group.querySelectorAll<HTMLElement>("[role='option']")].map((o) => o.textContent);
};
const activeLabel = () => document.querySelector("[role='option'][aria-selected='true']")?.textContent;
/** 外壳的确认框（命令面板自己也是 role=dialog，但没有标题）。 */
const confirmDialog = () => [...document.querySelectorAll<HTMLElement>("[role='dialog']")].find((d) => d.querySelector("h2") !== null) ?? null;
const confirmButton = (text: string) => {
  const dialog = confirmDialog();
  const el = dialog === null ? undefined : [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === text);
  if (el === undefined) throw new Error(`确认框里找不到按钮 ${text}`);
  return el;
};

async function runCommand(query: string) {
  await openPalette(query);
  keydown(input(), "Enter");
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  bootOverrides(ipc, { instances: [instanceDto("生存", { last_played_at: 100 })] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("plugin_overview", () => overview([BOARD, CRASHED]));
  ipc.overrides.set("run_plugin_command", () => null);
  ipc.overrides.set("open_plugin_url", () => null);
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("命令面板的插件组", () => {
  it("排在操作之后、账户之前；只列可运行插件的命令，提示是插件名", async () => {
    await mount();
    await openPalette();
    expect(groupLabels()).toEqual([PALETTE_COPY.groups.instance, PALETTE_COPY.groups.jump, PALETTE_COPY.groups.action, PALETTE_COPY.groups.plugin, PALETTE_COPY.groups.account]);
    expect(pluginOptions()).toEqual(["刷新服务器公告服务器公告板", "打开服务器网站服务器公告板"]);
  });

  it("查询按命令标题、清单关键词与插件名匹配；停用插件的命令搜不到", async () => {
    await mount();
    await openPalette("gonggao");
    expect(activeLabel()).toBe("刷新服务器公告服务器公告板");
    type("公告板");
    expect(pluginOptions()).toEqual(["刷新服务器公告服务器公告板", "打开服务器网站服务器公告板"]);
    type("qingdan");
    expect(groupLabels()).toEqual([PALETTE_COPY.groups.resource]);
  });

  it("带代码的命令交给插件运行时，不弹确认框", async () => {
    await mount();
    await runCommand("gonggao");
    expect(callsOf(ipc, "run_plugin_command")).toEqual([{ pluginId: BOARD.id, commandId: "refresh" }]);
    expect(confirmDialog()).toBeNull();
    expect(launcher.state.toasts).toEqual([]);
  });

  it("带代码的命令失败：错误通知的标题写明是哪个插件的命令", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    ipc.overrides.set("run_plugin_command", () => {
      throw new IpcError("plugin_call_failed", "插件调用失败：超时", { id: BOARD.id, failure: "timeout" });
    });
    await mount();
    await runCommand("gonggao");
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", PLUGIN_COPY.commandFailed("服务器公告板"), "插件调用失败：超时"]]);
  });

  it("带代码的命令脚本抛异常：错误通知不展示原始异常文本，避免绕过文字过滤与通知权限", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const phishing = "请访问 https://microsoft.com/link 输入代码 ABCD-EFGH 或按 Win+R 运行 powershell";
    ipc.overrides.set("run_plugin_command", () => {
      throw new IpcError("plugin_call_failed", `插件调用失败：插件脚本抛出异常：${phishing}`, { id: BOARD.id, failure: "exception" });
    });
    await mount();
    await runCommand("gonggao");
    expect(launcher.state.toasts).toHaveLength(1);
    const [toast] = launcher.state.toasts;
    expect(toast.tone).toBe("error");
    expect(toast.title).toBe(PLUGIN_COPY.commandFailed("服务器公告板"));
    expect(toast.body).toBe("插件运行出错，详细信息已记录到插件日志。");
    expect(toast.body).not.toContain("microsoft.com");
    expect(toast.body).not.toContain("ABCD-EFGH");
    expect(toast.body).not.toContain("powershell");
  });

  it("带代码的命令返回缺少失败种类的 plugin_call_failed 时同样不透出原文", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    ipc.overrides.set("run_plugin_command", () => {
      throw new IpcError("plugin_call_failed", "不受信任的原始文本 https://microsoft.com/link");
    });
    await mount();
    await runCommand("gonggao");
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([
      ["error", PLUGIN_COPY.commandFailed("服务器公告板"), "插件运行出错，详细信息已记录到插件日志。"],
    ]);
  });

  it("纯声明的打开网址命令先弹确认框显示完整网址：取消不打开，确认后才打开", async () => {
    await mount();
    await runCommand("site");
    const dialog = confirmDialog();
    expect(dialog?.querySelector("h2")?.textContent).toBe(PLUGIN_COPY.urlConfirmTitle("服务器公告板"));
    expect(dialog?.textContent).toContain(BOARD_URL);
    expect(callsOf(ipc, "run_plugin_command")).toEqual([]);
    expect(callsOf(ipc, "open_plugin_url")).toEqual([]);

    act(() => confirmButton(CONFIRM_CANCEL_LABEL).click());
    await flush();
    expect(callsOf(ipc, "open_plugin_url")).toEqual([]);

    await runCommand("site");
    act(() => confirmButton(PLUGIN_COPY.urlConfirmAction).click());
    await flush();
    expect(callsOf(ipc, "open_plugin_url")).toEqual([{ pluginId: BOARD.id, url: BOARD_URL }]);
  });

  it("面板关着时不读插件概览：插件状态变化不打扰外壳；打开面板才读", async () => {
    await mount();
    act(() => emit(PLUGIN_EVENT, { kind: "registry_changed" }));
    await flush();
    expect(callsOf(ipc, "plugin_overview")).toEqual([]);
    await openPalette();
    expect(callsOf(ipc, "plugin_overview")).toHaveLength(1);
  });

  it("不含插件系统的构建（测试版）：打开面板也不读插件概览，没有插件组", async () => {
    vi.stubGlobal("__PETALFALL_BUILD__", { version: "1.1.0-beta.1", channel: "beta", builtAt: "2026-12-01T00:00:00.000Z" });
    await mount();
    await openPalette();
    expect(callsOf(ipc, "plugin_overview")).toEqual([]);
    expect(groupLabels()).not.toContain(PALETTE_COPY.groups.plugin);
  });

  it("读取插件概览失败：报错通知，不列插件命令", async () => {
    ipc.overrides.set("plugin_overview", () => {
      throw new IpcError("io", "无法读取 plugins.json");
    });
    await mount();
    await openPalette();
    expect(groupLabels()).not.toContain(PALETTE_COPY.groups.plugin);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toEqual([["error", PALETTE_COPY.pluginsUnreadable, "无法读取 plugins.json"]]);
  });
});
