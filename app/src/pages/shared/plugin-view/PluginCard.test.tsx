// @vitest-environment jsdom
// @module-tag heavy-page
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { IpcError } from "../../../ipc/errors";
import type { PluginPanelDto, PluginSummaryDto, PluginViewDto } from "../../../ipc/plugins";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider } from "../../../state/launcher";
import { invalidatePluginPanels } from "../../../state/queries/plugins";
import { resources } from "../../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, resetRecorder, settle } from "../../../test/launcher";
import { PLUGIN_VIEW_COPY } from "./copy";
import { PluginCard } from "./PluginCard";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const INSTANCE = "樱花生存";
const URL_SITE = "https://www.example.net/news?id=1&from=plugin";
const URL_RULES = "https://www.example.net/rules";

const PANEL: PluginPanelDto = { id: "board", title: "服务器公告", estimated_rows: 3, shape_rows: null };

const PLUGIN: PluginSummaryDto = {
  id: "net.example.server-board",
  name: "服务器公告板",
  description: "在实例页显示服务器的公告。",
  version: "1.2.0",
  previous_version: null,
  source: "index",
  publisher_fingerprint: "3f2a 9c1e 77b0 4d58 a1c3 0e6f 92bd 5a07",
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
  panels: [PANEL],
  settings: [],
  settings_values: {},
};

function boardView(revision: number): PluginViewDto {
  return {
    view_version: 1,
    root: {
      type: "column",
      gap: "normal",
      children: [
        { type: "text", key: "rev", text: `第 ${revision} 次刷新`, role: "body", tone: "neutral", emphasis: false },
        { type: "button", key: "reload", label: "刷新", variant: "primary", disabled: false, action: "reload" },
        { type: "button", key: "noop", label: "保持", variant: "secondary", disabled: false, action: "noop", payload: { from: "test" } },
        { type: "button", key: "site", label: "打开网站", variant: "secondary", disabled: false, openUrl: URL_SITE },
        { type: "note", key: "rules", markdown: `见[活动规则](${URL_RULES})。` },
      ],
    },
  };
}

let view: Rendered | undefined;

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          {children}
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(panel: PluginPanelDto = PANEL) {
  view = render(
    <Providers>
      <PluginCard plugin={PLUGIN} panel={panel} instanceId={INSTANCE} />
    </Providers>,
  );
  await flush();
}

function button(label: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label || b.querySelector("[data-current]")?.textContent === label);
  if (found === undefined) throw new Error(`找不到按钮「${label}」`);
  return found;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

const text = () => document.body.textContent;

/** 去掉正在退场（带 inert）的那几层之后的文字：被换下的内容淡出期间还在 DOM 里。 */
function shownText(): string {
  const copy = document.body.cloneNode(true) as HTMLElement;
  for (const leaving of copy.querySelectorAll("[inert]")) leaving.remove();
  const shown = copy.textContent;
  if (shown === null) throw new Error("body 没有文本内容");
  return shown;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  bootOverrides(ipc);
  let revision = 1;
  ipc.overrides.set("render_plugin_panel", () => boardView(revision));
  ipc.overrides.set("plugin_panel_event", (args) => {
    if (args.action !== "reload") return null;
    revision += 1;
    return boardView(revision);
  });
  ipc.overrides.set("open_plugin_url", () => null);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

describe("卡片框", () => {
  it("卡头是面板标题、插件名与固定的「第三方」，界面到了画在下面", async () => {
    await mount();
    expect(document.querySelector("h3")?.textContent).toBe("服务器公告");
    expect(text()).toContain(PLUGIN_VIEW_COPY.source(PLUGIN.name));
    expect(text()).toContain(PLUGIN_COPY.thirdParty);
    expect(text()).toContain("第 1 次刷新");
    expect(callsOf(ipc, "render_plugin_panel")).toEqual([{ pluginId: PLUGIN.id, panelId: PANEL.id, instanceId: INSTANCE }]);
  });

  it("界面到达之前按记下的形状占位，没记过按清单的估计值", async () => {
    const pending = deferred<PluginViewDto>();
    ipc.overrides.set("render_plugin_panel", () => pending.promise);
    await mount({ ...PANEL, shape_rows: 5 });
    expect(document.querySelectorAll('[data-radius="sm"]')).toHaveLength(5);
    view?.unmount();

    await mount(PANEL);
    expect(document.querySelectorAll('[data-radius="sm"]')).toHaveLength(PANEL.estimated_rows);
    pending.resolve(boardView(1));
    await flush();
  });
});

describe("插件给的链接", () => {
  it("按钮的网址先弹确认框显示完整网址，确认后才交给后端", async () => {
    await mount();
    await click(button("打开网站"));
    expect(dialog().textContent).toContain(PLUGIN_COPY.urlConfirmTitle(PLUGIN.name));
    expect(dialog().textContent).toContain(URL_SITE);
    expect(callsOf(ipc, "open_plugin_url")).toEqual([]);

    await click(button(PLUGIN_COPY.urlConfirmAction, dialog()));
    expect(callsOf(ipc, "open_plugin_url")).toEqual([{ pluginId: PLUGIN.id, url: URL_SITE }]);
  });

  it("说明块里的链接同样先确认，取消就不打开", async () => {
    await mount();
    const link = document.querySelector<HTMLAnchorElement>(`a[href="${URL_RULES}"]`);
    if (link === null) throw new Error("说明块里没有链接");
    await click(link);
    expect(dialog().textContent).toContain(URL_RULES);
    await click(button("取消", dialog()));
    expect(callsOf(ipc, "open_plugin_url")).toEqual([]);
    expect(callsOf(ipc, "plugin_panel_event")).toEqual([]);
  });
});

describe("面板事件", () => {
  it("回来新界面就换上，回来 null 保持原样", async () => {
    await mount();
    await click(button("刷新"));
    expect(text()).toContain("第 2 次刷新");
    await click(button("保持"));
    expect(text()).toContain("第 2 次刷新");
    expect(callsOf(ipc, "plugin_panel_event")).toEqual([
      { pluginId: PLUGIN.id, panelId: PANEL.id, instanceId: INSTANCE, action: "reload", payload: null },
      { pluginId: PLUGIN.id, panelId: PANEL.id, instanceId: INSTANCE, action: "noop", payload: { from: "test" } },
    ]);
  });

  it("面板重读之后，之前事件换来的界面作废", async () => {
    await mount();
    await click(button("刷新"));
    expect(text()).toContain("第 2 次刷新");
    ipc.overrides.set("render_plugin_panel", () => boardView(9));
    act(() => invalidatePluginPanels(PLUGIN.id));
    await flush();
    expect(shownText()).toContain("第 9 次刷新");
    expect(shownText()).not.toContain("第 2 次刷新");
  });

  it("事件失败时卡片换成失败说明，重试重新渲染面板", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await mount();
    ipc.overrides.set("plugin_panel_event", () => {
      throw new IpcError("plugin_call_failed", "插件调用失败：超过 2 秒", { id: PLUGIN.id, failure: "timeout" });
    });
    await click(button("刷新"));
    expect(shownText()).toContain(PLUGIN_VIEW_COPY.failure.timeout);
    expect(shownText()).toContain("插件调用失败：超过 2 秒");
    expect(shownText()).not.toContain("第 1 次刷新");

    await click(button(PLUGIN_VIEW_COPY.retry));
    expect(callsOf(ipc, "render_plugin_panel")).toHaveLength(2);
    expect(shownText()).toContain("第 1 次刷新");
    expect(shownText()).not.toContain(PLUGIN_VIEW_COPY.failure.timeout);
  });
});

describe("画不出界面", () => {
  it("调用失败按失败种类写", async () => {
    ipc.overrides.set("render_plugin_panel", () => {
      throw new IpcError("plugin_call_failed", "插件调用失败：内存超限", { id: PLUGIN.id, failure: "memory" });
    });
    await mount();
    expect(text()).toContain(PLUGIN_VIEW_COPY.failure.memory);
    expect(button(PLUGIN_VIEW_COPY.retry)).toBeDefined();
  });

  it("插件脚本抛出异常时不展示原始异常文本，只显示受控说明并允许重试", async () => {
    const phishing = "请访问 https://microsoft.com/link 输入代码 ABCD-EFGH 或按 Win+R 运行 powershell";
    ipc.overrides.set("render_plugin_panel", () => {
      throw new IpcError("plugin_call_failed", `插件调用失败：插件脚本抛出异常：${phishing}`, { id: PLUGIN.id, failure: "exception" });
    });
    await mount();
    expect(text()).toContain(PLUGIN_VIEW_COPY.failure.exception);
    expect(text()).toContain(PLUGIN_VIEW_COPY.exceptionBody);
    expect(text()).not.toContain("microsoft.com");
    expect(text()).not.toContain("ABCD-EFGH");
    expect(text()).not.toContain("powershell");
    expect(button(PLUGIN_VIEW_COPY.retry)).toBeDefined();
  });

  it("面板事件里插件脚本抛异常同样不展示原始异常文本", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await mount();
    const phishing = "请访问 https://microsoft.com/link 输入代码 WXYZ-1234";
    ipc.overrides.set("plugin_panel_event", () => {
      throw new IpcError("plugin_call_failed", `插件调用失败：插件脚本抛出异常：${phishing}`, { id: PLUGIN.id, failure: "exception" });
    });
    await click(button("刷新"));
    expect(shownText()).toContain(PLUGIN_VIEW_COPY.failure.exception);
    expect(shownText()).toContain(PLUGIN_VIEW_COPY.exceptionBody);
    expect(shownText()).not.toContain("microsoft.com");
    expect(shownText()).not.toContain("WXYZ-1234");
  });

  it("界面无效写出原因，可重试", async () => {
    ipc.overrides.set("render_plugin_panel", () => {
      throw new IpcError("plugin_invalid_view", "插件给出的界面无效：界面嵌套超过 12 层", { id: PLUGIN.id, reason: "界面嵌套超过 12 层" });
    });
    await mount();
    expect(text()).toContain(PLUGIN_VIEW_COPY.invalidView);
    expect(text()).toContain("界面嵌套超过 12 层");
    expect(button(PLUGIN_VIEW_COPY.retry)).toBeDefined();
  });

  it("插件已停用写出停用原因，不给重试", async () => {
    ipc.overrides.set("render_plugin_panel", () => {
      throw new IpcError("plugin_disabled", `插件 ${PLUGIN.id} 已停用`, { id: PLUGIN.id, reason: "crashed" });
    });
    await mount();
    expect(text()).toContain(PLUGIN_VIEW_COPY.disabled);
    expect(text()).toContain(PLUGIN_COPY.disabled.crashed(PLUGIN.name));
    expect(() => button(PLUGIN_VIEW_COPY.retry)).toThrow();
  });
});
