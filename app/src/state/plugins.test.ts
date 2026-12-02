// @vitest-environment jsdom
// 插件动作入口的缓存联动：强制刷新索引时覆盖缓存并失效概览，请求在途期间索引条目被卸载清理也不抛错。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import type { PluginIndexDto } from "../ipc/plugins";
import type { IpcRecorder } from "../test/fake-bridge";
import { callsOf, deferred, resetRecorder } from "../test/launcher";
import { refreshIndex } from "./plugins";
import { invalidatePluginIndex, PLUGIN_INDEX_RESOURCE, PLUGIN_OVERVIEW_RESOURCE } from "./queries/plugins";
import { resources } from "./resource";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

function indexDto(updatedAt: number): PluginIndexDto {
  return { updated_at: updatedAt, stale: false, entries: [] };
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 6; i++) await Promise.resolve();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  resources.clear();
});

afterEach(() => {
  resources.clear();
  vi.useRealTimers();
});

describe("refreshIndex", () => {
  it("首次读取失败处于 error 态时，刷新在途期间卸载触发清理，回包后不抛错且正常使概览失效", async () => {
    let overviewReads = 0;
    const readOverview = () => Promise.resolve(++overviewReads);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(1);

    const unsubscribe = resources.subscribe(
      PLUGIN_INDEX_RESOURCE,
      () => Promise.reject(new IpcError("network_failed", "离线")),
      () => {},
    );
    await flushMicrotasks();
    expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).status).toBe("error");

    const pending = deferred<PluginIndexDto>();
    ipc.overrides.set("plugin_index", () => pending.promise);
    const refreshing = refreshIndex();

    // 卸载索引卡并推进宏任务：sweepIfAbandoned 删除出错的 plugin-index 条目
    unsubscribe();
    vi.runAllTimers();

    const fresh = indexDto(200);
    pending.resolve(fresh);
    await expect(refreshing).resolves.toEqual(fresh);
    expect(callsOf(ipc, "plugin_index")).toEqual([{ refresh: true }]);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(2);
  });

  it("索引条目在刷新在途期间被失效丢弃时，回包后同样不抛错且正常使概览失效", async () => {
    let overviewReads = 0;
    const readOverview = () => Promise.resolve(++overviewReads);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(1);

    const unsubscribe = resources.subscribe(
      PLUGIN_INDEX_RESOURCE,
      () => Promise.resolve(indexDto(100)),
      () => {},
    );
    await flushMicrotasks();
    expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).status).toBe("ready");

    const pending = deferred<PluginIndexDto>();
    ipc.overrides.set("plugin_index", () => pending.promise);
    const refreshing = refreshIndex();

    unsubscribe();
    invalidatePluginIndex();

    const fresh = indexDto(300);
    pending.resolve(fresh);
    await expect(refreshing).resolves.toEqual(fresh);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(2);
  });

  it("索引仍在订阅时直接把新索引写入缓存，不再按 refresh=false 重读，同时使概览失效", async () => {
    let overviewReads = 0;
    const readOverview = () => Promise.resolve(++overviewReads);
    expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(1);

    let initialReads = 0;
    const unsubscribe = resources.subscribe(
      PLUGIN_INDEX_RESOURCE,
      () => {
        initialReads += 1;
        return Promise.resolve(indexDto(100));
      },
      () => {},
    );
    try {
      await flushMicrotasks();
      expect(initialReads).toBe(1);

      const fresh = indexDto(400);
      ipc.overrides.set("plugin_index", () => fresh);
      await expect(refreshIndex()).resolves.toEqual(fresh);
      await flushMicrotasks();

      expect(initialReads).toBe(1);
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE)).toEqual({ status: "ready", data: fresh, error: null, refreshing: false });
      expect(await resources.read(PLUGIN_OVERVIEW_RESOURCE, readOverview)).toBe(2);
    } finally {
      unsubscribe();
    }
  });

  it("初次加载仍在 loading 态时完成刷新，会用新索引覆盖缓存并丢弃晚到的旧结果", async () => {
    const initial = deferred<PluginIndexDto>();
    const unsubscribe = resources.subscribe(PLUGIN_INDEX_RESOURCE, () => initial.promise, () => {});
    try {
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).status).toBe("loading");

      const fresh = indexDto(500);
      ipc.overrides.set("plugin_index", () => fresh);
      await expect(refreshIndex()).resolves.toEqual(fresh);
      await flushMicrotasks();
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE)).toEqual({ status: "ready", data: fresh, error: null, refreshing: false });

      // 晚到的初次请求不会覆盖刷新结果
      initial.resolve(indexDto(100));
      await flushMicrotasks();
      expect(resources.snapshot(PLUGIN_INDEX_RESOURCE).data).toEqual(fresh);
    } finally {
      unsubscribe();
    }
  });
});
