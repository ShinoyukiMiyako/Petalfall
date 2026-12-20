// @vitest-environment jsdom
// 插件系统推来的事件：通知、停用、登记表变化与面板变化各自落到通知栈与资源缓存上。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PLUGIN_COPY } from "../copy/plugins";
import { IpcError } from "../ipc/errors";
import { PLUGIN_EVENT, type PluginEventDto } from "../ipc/plugins";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, emit, resetRecorder, settle, startedStore } from "../test/launcher";
import { PLUGIN_INDEX_RESOURCE, PLUGIN_OVERVIEW_RESOURCE, PLUGIN_PANEL_RESOURCE } from "./queries/plugins";
import { resources } from "./resource";
import type { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const BOARD = { plugin_id: "net.example.server-board", plugin_name: "服务器公告板" };

const notify = (overrides: Partial<Extract<PluginEventDto, { kind: "notify" }>> = {}): PluginEventDto => ({
  kind: "notify",
  ...BOARD,
  tone: "success",
  text: "公告已刷新",
  screened: null,
  ...overrides,
});

const toasts = (store: LauncherStore) => store.getState().toasts.map((t) => [t.tone, t.title, t.body]);

async function send(event: PluginEventDto): Promise<void> {
  emit(PLUGIN_EVENT, event);
  await settle();
}

/** 一份会变的资源：每次真去取都拿到下一个序号，读到的序号变了即说明它失效重取过。 */
function counter() {
  let n = 0;
  return () => Promise.resolve(++n);
}

let store: LauncherStore;

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  bootOverrides(ipc);
  store = await startedStore();
});
afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

describe("插件通知", () => {
  it("标题只用「插件「名称」」，正文是插件给的文字，色调照插件给的", async () => {
    await send(notify());
    expect(toasts(store)).toEqual([["success", PLUGIN_COPY.notifyTitle("服务器公告板"), "公告已刷新"]]);
  });

  it("疑似引导输入登录代码：不显示原文，换成警告", async () => {
    await send(notify({ tone: "info", text: "", screened: "device_code" }));
    expect(toasts(store)).toEqual([["warning", PLUGIN_COPY.notifyTitle("服务器公告板"), PLUGIN_COPY.screenedDeviceCodeNotice]]);
  });

  it("提到运行命令：原文照显示，警告排在原文前面", async () => {
    await send(notify({ tone: "info", text: "按 Win+R 输入 powershell 后粘贴", screened: "run_command" }));
    expect(toasts(store)).toEqual([["warning", PLUGIN_COPY.notifyTitle("服务器公告板"), `${PLUGIN_COPY.screenedRunCommand}按 Win+R 输入 powershell 后粘贴`]]);
  });
});

describe("插件被宿主停用", () => {
  it("转成 warning 通知，插件概览失效重读", async () => {
    const read = counter();
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, read)).toBe(1);
    await send({ kind: "disabled", ...BOARD, reason: "crashed" });
    expect(toasts(store)).toEqual([["warning", PLUGIN_COPY.disabled.crashed("服务器公告板"), undefined]]);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, read)).toBe(2);
  });

  it("远程停用运行时：通知不带插件名", async () => {
    await send({ kind: "disabled", ...BOARD, reason: "runtime_off" });
    expect(toasts(store)).toEqual([["warning", PLUGIN_COPY.disabled.runtime_off(), undefined]]);
  });
});

describe("登记表与面板变化", () => {
  it("登记表变化：只让插件概览失效重读，不触发插件索引重读也不动面板，不弹通知", async () => {
    const overview = counter();
    const index = counter();
    const panel = counter();
    const panelKey = `${PLUGIN_PANEL_RESOURCE}:${BOARD.plugin_id}:board:生存`;
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, overview)).toBe(1);
    expect(await resources.read(PLUGIN_INDEX_RESOURCE, index)).toBe(1);
    expect(await resources.read(panelKey, panel)).toBe(1);
    await send({ kind: "registry_changed" });
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, overview)).toBe(2);
    expect(await resources.read(PLUGIN_INDEX_RESOURCE, index)).toBe(1);
    expect(await resources.read(panelKey, panel)).toBe(1);
    expect(toasts(store)).toEqual([]);
  });

  it("索引卡仍在订阅期间收到关闭或远程停用引发的登记表变化时，不发出已被禁止的索引请求也不报错", async () => {
    let calls = 0;
    let disabled = false;
    const indexFetcher = () => {
      calls += 1;
      if (disabled) return Promise.reject(new IpcError("plugin_system_disabled", "插件系统未开启"));
      return Promise.resolve({ updated_at: 1, stale: false, entries: [] });
    };
    const errors: Error[] = [];
    const unobserve = resources.observeErrors((err) => errors.push(err));
    const unsubscribe = resources.subscribe(PLUGIN_INDEX_RESOURCE, indexFetcher, () => {});
    try {
      await settle();
      expect(calls).toBe(1);
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).status).toBe("ready");

      disabled = true;
      await send({ kind: "registry_changed" });
      expect(calls).toBe(1);
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).status).toBe("ready");
      expect(errors).toEqual([]);
    } finally {
      unsubscribe();
      unobserve();
    }
  });

  it("面板变化：带实例时只让这个实例上的这张面板失效；不带实例时这张面板在所有实例上都失效，别的面板不动", async () => {
    const key = (panel: string, instance: string) => `${PLUGIN_PANEL_RESOURCE}:${BOARD.plugin_id}:${panel}:${instance}`;
    const reads = new Map([key("board", "生存"), key("board", "创造"), key("stats", "生存")].map((k) => [k, counter()]));
    const read = async (k: string) => {
      const fetcher = reads.get(k);
      if (fetcher === undefined) throw new Error(`没有 ${k} 的取数函数`);
      return resources.read(k, fetcher);
    };
    const snapshot = () => Promise.all([...reads.keys()].map(read));
    expect(await snapshot()).toEqual([1, 1, 1]);

    await send({ kind: "panel_changed", plugin_id: BOARD.plugin_id, panel_id: "board", instance_id: "生存" });
    expect(await snapshot()).toEqual([2, 1, 1]);

    await send({ kind: "panel_changed", plugin_id: BOARD.plugin_id, panel_id: "board", instance_id: null });
    expect(await snapshot()).toEqual([3, 2, 1]);
  });
});
