// @vitest-environment jsdom
// @module-tag heavy-page
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { PLUGIN_COPY } from "../../copy/plugins";
import type { PluginOverviewDto, PluginSummaryDto, PluginViewDto } from "../../ipc/plugins";
import { MOCK_DOWNLOADS_DIR } from "../../ipc/mock/handlers/modpack";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { invalidatePluginOverview } from "../../state/queries/plugins";
import { resources } from "../../state/resource";
import { routeKey, type InstanceTab } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { PickFolderProvider } from "../discover/platform";
import InstancePage from "./index";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

/** 假后端种子里的实例，概览与各标签的查询都由假后端照常给出。 */
const ID = "樱花生存";

const BOARD: PluginSummaryDto = {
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
  panels: [{ id: "board", title: "服务器公告", estimated_rows: 2, shape_rows: null }],
  settings: [],
  settings_values: {},
};

const BOARD_VIEW: PluginViewDto = { view_version: 1, root: { type: "text", text: "今晚 20:00 维护", role: "body", tone: "neutral", emphasis: false } };

function overviewOf(plugins: PluginSummaryDto[], systemEnabled = true): PluginOverviewDto {
  return {
    available: true,
    system_enabled: systemEnabled,
    developer_mode: false,
    api_level: 1,
    experimental: true,
    registry_recovered: false,
    runtime_off: false,
    index_updated_at: null,
    plugins,
  };
}

let view: Rendered | undefined;
let nav: NavApi;
let overview: PluginOverviewDto;

function Probe() {
  nav = useNav();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            <PickFolderProvider value={() => Promise.resolve(MOCK_DOWNLOADS_DIR)}>
              {children}
              <OverlayRoot />
            </PickFolderProvider>
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function open(tab: InstanceTab) {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab }));
  await flush();
}

/** 标签条上各标签的取值，按显示顺序。 */
function tabValues(): string[] {
  return [...document.querySelectorAll<HTMLElement>('[role="tab"]')].map((tab) => {
    const match = /-tab-(.+)$/.exec(tab.id);
    if (match === null) throw new Error(`标签的 id 不合约定：${tab.id}`);
    return match[1];
  });
}

function currentTab(): string {
  if (nav.route.page !== "instance") throw new Error(`当前不在实例页：${nav.route.page}`);
  return nav.route.tab;
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  bootOverrides(ipc);
  // 实例列表交回假后端：它认得种子里的实例，各标签的查询不会因实例不存在而失败
  ipc.overrides.delete("list_instances");
  overview = overviewOf([BOARD]);
  ipc.overrides.set("plugin_overview", () => overview);
  ipc.overrides.set("render_plugin_panel", () => BOARD_VIEW);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

describe("实例页的「扩展」标签", () => {
  it("插件系统开着、有可运行插件声明了面板时接在标签条末尾，打开后每个面板一张插件卡", async () => {
    await open("overview");
    expect(tabValues()).toEqual(["overview", "mods", "resources", "settings", "logs", "crash", "extensions"]);

    act(() => nav.replace({ page: "instance", id: ID, tab: "extensions" }));
    await flush();
    expect(currentTab()).toBe("extensions");
    expect(document.body.textContent).toContain("服务器公告");
    expect(document.body.textContent).toContain(PLUGIN_COPY.thirdParty);
    expect(document.body.textContent).toContain("今晚 20:00 维护");
    expect(callsOf(ipc, "render_plugin_panel")).toEqual([{ pluginId: BOARD.id, panelId: "board", instanceId: ID }]);
  });

  it("插件系统关着时没有这个标签，路由指过去的换成概览", async () => {
    overview = overviewOf([BOARD], false);
    await open("extensions");
    expect(currentTab()).toBe("overview");
    expect(tabValues()).not.toContain("extensions");
    expect(callsOf(ipc, "render_plugin_panel")).toEqual([]);
  });

  it("插件都停用或都没有面板时同样不显示", async () => {
    overview = overviewOf([{ ...BOARD, status: "crashed" }, { ...BOARD, id: "net.example.no-panel", panels: [] }]);
    await open("extensions");
    expect(currentTab()).toBe("overview");
    expect(tabValues()).not.toContain("extensions");
  });

  it("测试版构建不读插件概览，也没有这个标签", async () => {
    vi.stubGlobal("__PETALFALL_BUILD__", { version: "1.1.0-beta.2", channel: "beta", builtAt: "2026-12-01T00:00:00.000Z" });
    await open("extensions");
    expect(currentTab()).toBe("overview");
    expect(tabValues()).not.toContain("extensions");
    expect(callsOf(ipc, "plugin_overview")).toEqual([]);
  });

  it("概览还在读时路由指着扩展标签就先留着它，读到没有面板再回落到概览", async () => {
    const pending = deferred<PluginOverviewDto>();
    ipc.overrides.set("plugin_overview", () => pending.promise);
    await open("extensions");
    expect(currentTab()).toBe("extensions");
    expect(tabValues()).toContain("extensions");

    pending.resolve(overviewOf([], true));
    await flush();
    expect(currentTab()).toBe("overview");
    expect(tabValues()).not.toContain("extensions");
  });

  it("停在扩展标签上时插件被停用，标签撤下、回到概览", async () => {
    await open("extensions");
    expect(currentTab()).toBe("extensions");

    overview = overviewOf([{ ...BOARD, status: "crashed" }]);
    act(() => invalidatePluginOverview());
    await flush();
    expect(currentTab()).toBe("overview");
    expect(tabValues()).not.toContain("extensions");
  });
});
