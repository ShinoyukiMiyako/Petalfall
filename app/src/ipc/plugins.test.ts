import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  acceptPluginUpdate,
  installPlugin,
  onPluginEvent,
  openPluginUrl,
  PLUGIN_EVENT,
  pluginIcon,
  pluginIndex,
  pluginLog,
  pluginOverview,
  pluginPanelEvent,
  previewPluginInstall,
  renderPluginPanel,
  rollbackPlugin,
  runPluginCommand,
  setPluginEnabled,
  setPluginPermission,
  setPluginSetting,
  setPluginSystem,
  uninstallPlugin,
  validatePluginView,
} from "./plugins";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Tauri 窗口里的插件命令", () => {
  it("18 条命令的命令名与参数键与 Rust 签名一致", async () => {
    vi.mocked(tauriInvoke).mockResolvedValue(null);
    await pluginOverview();
    await setPluginSystem({ enabled: true });
    await setPluginSystem({ developerMode: false });
    await pluginIndex(true);
    await previewPluginInstall({ kind: "index", id: "net.example.board", version: "1.2.0" });
    await installPlugin("tok-1");
    await uninstallPlugin("net.example.board");
    await rollbackPlugin("net.example.board");
    await setPluginEnabled("net.example.board", false);
    await setPluginPermission("net.example.board", "network:status.example.net", false);
    await acceptPluginUpdate("net.example.board");
    await setPluginSetting("net.example.board", "region", "cn");
    await renderPluginPanel("net.example.board", "board", "生存");
    await pluginPanelEvent("net.example.board", "board", "生存", "reload", { page: 2 });
    await runPluginCommand("net.example.board", "refresh");
    await openPluginUrl("net.example.board", "https://www.example.net/");
    await pluginLog("net.example.board");
    await validatePluginView('{"type":"divider"}');
    vi.mocked(tauriInvoke).mockResolvedValueOnce(new ArrayBuffer(4));
    await pluginIcon("net.example.board");

    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["plugin_overview", undefined],
      ["set_plugin_system", { enabled: true }],
      ["set_plugin_system", { developerMode: false }],
      ["plugin_index", { refresh: true }],
      ["preview_plugin_install", { source: { kind: "index", id: "net.example.board", version: "1.2.0" } }],
      ["install_plugin", { token: "tok-1" }],
      ["uninstall_plugin", { id: "net.example.board" }],
      ["rollback_plugin", { id: "net.example.board" }],
      ["set_plugin_enabled", { id: "net.example.board", enabled: false }],
      ["set_plugin_permission", { id: "net.example.board", permission: "network:status.example.net", granted: false }],
      ["accept_plugin_update", { id: "net.example.board" }],
      ["set_plugin_setting", { id: "net.example.board", key: "region", value: "cn" }],
      ["render_plugin_panel", { pluginId: "net.example.board", panelId: "board", instanceId: "生存" }],
      ["plugin_panel_event", { pluginId: "net.example.board", panelId: "board", instanceId: "生存", action: "reload", payload: { page: 2 } }],
      ["run_plugin_command", { pluginId: "net.example.board", commandId: "refresh" }],
      ["open_plugin_url", { pluginId: "net.example.board", url: "https://www.example.net/" }],
      ["plugin_log", { id: "net.example.board" }],
      ["validate_plugin_view", { json: '{"type":"divider"}' }],
      ["plugin_icon", { id: "net.example.board" }],
    ]);
    expect(new Set(vi.mocked(tauriInvoke).mock.calls.map(([cmd]) => cmd)).size).toBe(18);
  });

  it("图标：后端回的原始字节原样交出，字节数组收成同样内容的 ArrayBuffer", async () => {
    const raw = new Uint8Array([0x89, 0x50, 0x4e, 0x47]).buffer;
    vi.mocked(tauriInvoke).mockResolvedValueOnce(raw).mockResolvedValueOnce([0x89, 0x50, 0x4e, 0x47]);
    expect(await pluginIcon("net.example.board")).toBe(raw);
    const fromArray = await pluginIcon("net.example.board");
    expect(fromArray).toBeInstanceOf(ArrayBuffer);
    expect([...new Uint8Array(fromArray)]).toEqual([0x89, 0x50, 0x4e, 0x47]);
  });

  it("事件订阅在 petalfall://plugin 上，处理函数只拿到负载", async () => {
    let deliver: ((event: { payload: unknown }) => void) | null = null;
    vi.mocked(tauriListen).mockImplementation(async (_event, handler) => {
      deliver = handler as (event: { payload: unknown }) => void;
      return () => undefined;
    });
    const seen: unknown[] = [];
    await onPluginEvent((event) => seen.push(event));
    expect(PLUGIN_EVENT).toBe("petalfall://plugin");
    expect(vi.mocked(tauriListen).mock.calls[0][0]).toBe(PLUGIN_EVENT);
    if (deliver === null) throw new Error("没有登记事件处理函数");
    (deliver as (event: { payload: unknown }) => void)({ payload: { kind: "registry_changed" } });
    expect(seen).toEqual([{ kind: "registry_changed" }]);
  });
});
