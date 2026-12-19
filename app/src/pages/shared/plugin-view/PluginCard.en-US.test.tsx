// @vitest-environment jsdom
// @module-tag heavy-page
// 英文界面的插件卡：后端给的「界面无效」原因只有简体中文、调用失败的原因与标题重复，都不显示，改为指向插件日志。
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { IpcError } from "../../../ipc/errors";
import type { PluginPanelDto, PluginSummaryDto } from "../../../ipc/plugins";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider } from "../../../state/launcher";
import { resources } from "../../../state/resource";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, resetRecorder, settle } from "../../../test/launcher";
import { PluginCard } from "./PluginCard";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const PANEL: PluginPanelDto = { id: "board", title: "Announcements", estimated_rows: 3, shape_rows: null };

const PLUGIN: PluginSummaryDto = {
  id: "net.example.server-board",
  name: "Server Board",
  description: "",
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
  panels: [PANEL],
  settings: [],
  settings_values: {},
};

let view: Rendered | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  bootOverrides(ipc);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

async function mount(): Promise<void> {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <PluginCard plugin={PLUGIN} panel={PANEL} instanceId="survival" />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await act(async () => {
    await settle(20);
  });
}

it("界面无效时写出标题并指向插件日志，不露出后端的中文原因", async () => {
  ipc.overrides.set("render_plugin_panel", () => {
    throw new IpcError("plugin_invalid_view", "插件给出的界面无效：界面嵌套超过 12 层", { id: PLUGIN.id, reason: "界面嵌套超过 12 层" });
  });
  await mount();
  const shown = document.body.textContent;
  expect(shown).toContain("The plugin provided an invalid interface");
  expect(shown).toContain("Details are in the plugin log.");
  expect(shown).not.toContain("界面嵌套超过 12 层");
});

it("调用失败时正文不重复标题，指向插件日志", async () => {
  ipc.overrides.set("render_plugin_panel", () => {
    throw new IpcError("plugin_call_failed", "插件调用失败：插件调用超时", { id: PLUGIN.id, failure: "timeout" });
  });
  await mount();
  const shown = document.body.textContent;
  expect(shown?.split("The plugin took too long to respond")).toHaveLength(2);
  expect(shown).toContain("Details are in the plugin log.");
});
