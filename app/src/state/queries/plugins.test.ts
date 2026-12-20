import { expect, it, vi } from "vitest";
import type { PluginOverviewDto, PluginSummaryDto } from "../../ipc/plugins";
import type { IpcRecorder } from "../../test/fake-bridge";
import { readPluginOverview } from "./plugins";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const plugin = (over: Partial<PluginSummaryDto>): PluginSummaryDto => ({
  id: "org.example.board",
  name: "Board",
  description: "Shows announcements.",
  version: "1.0.0",
  previous_version: null,
  source: "index",
  publisher_fingerprint: null,
  license: "MIT",
  repository: null,
  enabled: true,
  status: "ok",
  has_icon: false,
  has_code: false,
  permissions: [],
  pending_update: null,
  update_available: null,
  commands: [],
  panels: [],
  settings: [],
  settings_values: {},
  ...over,
});

/** 一个读得出、一个读不出清单的插件，取它们此刻的简介。 */
async function descriptions(): Promise<string[]> {
  const overview: PluginOverviewDto = {
    available: true,
    system_enabled: true,
    developer_mode: false,
    api_level: 1,
    experimental: false,
    registry_recovered: false,
    runtime_off: false,
    index_updated_at: null,
    plugins: [plugin({}), plugin({ id: "org.example.broken", description: "", manifest_error: "插件包无效：缺少 plugin.json" })],
  };
  ipc.overrides.set("plugin_overview", () => overview);
  return (await readPluginOverview()).plugins.map((p) => p.description);
}

it("清单读不出的插件在简介的位置写原因，读得出的不动", async () => {
  expect(await descriptions()).toEqual(["Shows announcements.", "无法读取插件清单：插件包无效：缺少 plugin.json"]);
});
