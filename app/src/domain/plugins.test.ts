import { describe, expect, it } from "vitest";
import type { PluginOverviewDto, PluginPanelDto, PluginSummaryDto } from "../ipc/plugins";
import { extensionsTabVisible, panelPlaceholderRows, pluginsAvailable, runnablePlugins } from "./plugins";

const BUILT_AT = "2026-12-01T00:00:00.000Z";

const PANEL: PluginPanelDto = { id: "board", title: "服务器公告", estimated_rows: 6, shape_rows: null };

function plugin(patch: Partial<PluginSummaryDto> = {}): PluginSummaryDto {
  return {
    id: "net.example.board",
    name: "服务器公告板",
    description: "显示服务器公告",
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
    ...patch,
  };
}

function overview(plugins: PluginSummaryDto[], patch: Partial<PluginOverviewDto> = {}): PluginOverviewDto {
  return {
    available: true,
    system_enabled: true,
    developer_mode: false,
    api_level: 1,
    experimental: true,
    registry_recovered: false,
    runtime_off: false,
    index_updated_at: null,
    plugins,
    ...patch,
  };
}

describe("插件系统的可用性", () => {
  it("预览版与本机构建有插件系统，测试版与正式版没有", () => {
    expect(pluginsAvailable({ version: "1.1.0-dev.3", channel: "preview", builtAt: BUILT_AT })).toBe(true);
    expect(pluginsAvailable({ version: "1.0.0", channel: "local", builtAt: BUILT_AT })).toBe(true);
    expect(pluginsAvailable({ version: "1.1.0-beta.1", channel: "beta", builtAt: BUILT_AT })).toBe(false);
    expect(pluginsAvailable({ version: "1.1.0", channel: "stable", builtAt: BUILT_AT })).toBe(false);
  });
});

describe("扩展标签与可运行的插件", () => {
  it("系统开着、有一个状态为 ok 的已启用插件声明了面板时显示扩展标签", () => {
    expect(extensionsTabVisible(overview([plugin()]))).toBe(true);
  });

  it("系统关着、本构建没有插件系统、概览还没读到时都不显示，也没有可运行的插件", () => {
    expect(extensionsTabVisible(overview([plugin()], { system_enabled: false }))).toBe(false);
    expect(runnablePlugins(overview([plugin()], { system_enabled: false }))).toEqual([]);
    expect(extensionsTabVisible(overview([plugin()], { available: false }))).toBe(false);
    expect(extensionsTabVisible(null)).toBe(false);
    expect(runnablePlugins(null)).toEqual([]);
  });

  it("用户关掉或被宿主停用的插件不算：扩展标签不显示，命令面板也不列它", () => {
    const off = plugin({ id: "net.example.off", enabled: false, status: "disabled" });
    const crashed = plugin({ id: "net.example.crashed", status: "crashed" });
    const runtimeOff = plugin({ id: "net.example.remote", status: "runtime_off" });
    expect(extensionsTabVisible(overview([off, crashed, runtimeOff]))).toBe(false);
    expect(runnablePlugins(overview([off, crashed, runtimeOff]))).toEqual([]);
  });

  it("可运行的插件都没有声明面板时不显示扩展标签，命令面板照常列出它们", () => {
    const commandsOnly = plugin({ id: "net.example.export", panels: [] });
    expect(extensionsTabVisible(overview([commandsOnly]))).toBe(false);
    expect(runnablePlugins(overview([commandsOnly, plugin({ id: "net.example.off", enabled: false, status: "disabled" })])).map((p) => p.id)).toEqual(["net.example.export"]);
  });
});

describe("面板首帧占位", () => {
  it("没渲染过用清单声明的估计行数，渲染过用记下的行数", () => {
    expect(panelPlaceholderRows(PANEL)).toBe(6);
    expect(panelPlaceholderRows({ ...PANEL, shape_rows: 9 })).toBe(9);
  });
});
