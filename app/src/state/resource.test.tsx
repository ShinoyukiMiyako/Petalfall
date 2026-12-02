// @vitest-environment jsdom
import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import { deferred } from "../test/launcher";
import { render } from "../test/dom";
import { matchesPrefix, ResourceCache, usePeekResource, useResource, type ResourceResult } from "./resource";

const tick = () => act(async () => undefined);

describe("资源缓存：同 key 共享一次请求", () => {
  it("两个组件同时要同一份数据只发一次请求，结果一起拿到", async () => {
    const cache = new ResourceCache();
    const fetcher = vi.fn(() => Promise.resolve(["sodium.jar", "lithium.jar"]));
    const seen: ResourceResult<string[]>[] = [];
    function Probe() {
      seen.push(useResource("mods:生存", fetcher, cache));
      return null;
    }
    const view = render(
      <>
        <Probe />
        <Probe />
      </>,
    );
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(1);
    const last = seen.slice(-2);
    expect(last.map((r) => r.status)).toEqual(["ready", "ready"]);
    expect(last[0].data).toEqual(["sodium.jar", "lithium.jar"]);
    view.unmount();
  });

  it("命令式 read 与订阅者共享进行中的请求，命中缓存直接返回", async () => {
    const cache = new ResourceCache();
    const d = deferred<number>();
    const fetcher = vi.fn(() => d.promise);
    const off = cache.subscribe("crash:A", fetcher, () => undefined);
    const read = cache.read("crash:A", fetcher);
    expect(fetcher).toHaveBeenCalledTimes(1);
    d.resolve(7);
    await expect(read).resolves.toBe(7);
    await expect(cache.read("crash:A", fetcher)).resolves.toBe(7);
    expect(fetcher).toHaveBeenCalledTimes(1);
    off();
  });

  it.each([
    ["关上（key 为 null）", null],
    ["换看别的实例", "mods:创造"],
  ])("组件%s之后，别的组件还在看的旧 key 失效重取仍取旧 key 的数据", async (_name, next) => {
    const cache = new ResourceCache();
    const calls: string[] = [];
    const fetchFor = (key: string | null) => () => {
      if (key === null) throw new Error("未启用的查询被调用");
      calls.push(key);
      return Promise.resolve(`${key} 的列表`);
    };
    function Probe({ k }: { k: string | null }) {
      useResource(k, fetchFor(k), cache);
      return null;
    }
    // 后订阅的那个登记了条目的取数函数，随后换了 key
    const view = render(<Probe k="mods:生存" />);
    view.rerender(
      <>
        <Probe k="mods:生存" />
        <Probe k="mods:生存" />
      </>,
    );
    await tick();
    view.rerender(
      <>
        <Probe k="mods:生存" />
        <Probe k={next} />
      </>,
    );
    await tick();
    calls.length = 0;
    cache.invalidate("mods:生存");
    await tick();
    expect(calls).toEqual(["mods:生存"]);
    expect(cache.snapshot("mods:生存")).toMatchObject({ status: "ready", data: "mods:生存 的列表", refreshing: false });
    view.unmount();
  });

  it("key 为 null 时不请求，保持 loading", async () => {
    const fetcher = vi.fn(() => Promise.resolve(1));
    let result: ResourceResult<number> | null = null;
    function Probe() {
      result = useResource(null, fetcher, new ResourceCache());
      return null;
    }
    const view = render(<Probe />);
    await tick();
    expect(fetcher).not.toHaveBeenCalled();
    expect(result).toMatchObject({ status: "loading", data: undefined });
    view.unmount();
  });
});

describe("资源缓存：按前缀失效", () => {
  it("前缀按冒号分段：history:1.21 不误伤 history:1.21.1", () => {
    expect(matchesPrefix("history:1.21", "history:1.21")).toBe(true);
    expect(matchesPrefix("history:1.21:checks", "history:1.21")).toBe(true);
    expect(matchesPrefix("history:1.21.1", "history:1.21")).toBe(false);
    expect(matchesPrefix("historyx", "history")).toBe(false);
  });

  it("有人在看的立即重取并保留旧数据，没人看的丢弃，下次再要时重新请求", async () => {
    const cache = new ResourceCache();
    let n = 0;
    const fetch = vi.fn(() => Promise.resolve(++n));
    const other = vi.fn(() => Promise.resolve("untouched"));
    const offWatched = cache.subscribe("history:1.21", fetch, () => undefined);
    const offChecks = cache.subscribe("history:1.21:checks", fetch, () => undefined);
    const offSibling = cache.subscribe("history:1.21.1", other, () => undefined);
    await tick();
    expect(fetch).toHaveBeenCalledTimes(2);
    offChecks();

    cache.invalidate("history:1.21");
    expect(cache.snapshot("history:1.21")).toMatchObject({ status: "ready", data: 1, refreshing: true });
    expect(cache.snapshot("history:1.21:checks")).toMatchObject({ status: "loading" });
    await tick();
    expect(fetch).toHaveBeenCalledTimes(3);
    expect(cache.snapshot("history:1.21")).toMatchObject({ status: "ready", data: 3, refreshing: false });
    expect(other).toHaveBeenCalledTimes(1);

    const again = cache.subscribe("history:1.21:checks", fetch, () => undefined);
    await tick();
    expect(fetch).toHaveBeenCalledTimes(4);
    for (const off of [offWatched, offSibling, again]) off();
  });

  it("失效后旧请求晚到的结果丢弃，不覆盖新数据", async () => {
    const cache = new ResourceCache();
    const slow = deferred<string>();
    const fast = deferred<string>();
    const queue = [slow, fast];
    const fetcher = vi.fn(() => {
      const next = queue.shift();
      if (next === undefined) throw new Error("多发了请求");
      return next.promise;
    });
    const off = cache.subscribe("mods:A", fetcher, () => undefined);
    cache.invalidate("mods");
    fast.resolve("新");
    await tick();
    slow.resolve("旧");
    await tick();
    expect(cache.snapshot("mods:A")).toMatchObject({ status: "ready", data: "新" });
    off();
  });

  it("重取失败进入 error 并保留上一次成功的数据；reload 重新请求", async () => {
    const cache = new ResourceCache();
    const results: (() => Promise<string>)[] = [() => Promise.resolve("v1"), () => Promise.reject(new Error("磁盘读不出来")), () => Promise.resolve("v3")];
    const fetcher = vi.fn(() => {
      const next = results.shift();
      if (next === undefined) throw new Error("多发了请求");
      return next();
    });
    const off = cache.subscribe("content:A", fetcher, () => undefined);
    await tick();
    cache.invalidate("content:A");
    await tick();
    const failed = cache.snapshot("content:A");
    expect(failed.status).toBe("error");
    expect(failed.data).toBe("v1");
    expect(failed.error?.message).toBe("磁盘读不出来");
    cache.reload("content:A");
    await tick();
    expect(cache.snapshot("content:A")).toMatchObject({ status: "ready", data: "v3" });
    off();
    expect(() => new ResourceCache().reload("nope")).toThrow("还没有被订阅过");
  });

  it("出错时手里还有上一次成功的数据：重试期间照常给出它，这次也失败时 error 里仍带着它", async () => {
    const cache = new ResourceCache();
    const retry = deferred<string>();
    const results: (() => Promise<string>)[] = [
      () => Promise.resolve("v1"),
      () => Promise.reject(new Error("网络断了")),
      () => retry.promise,
      () => Promise.reject(new Error("还是断的")),
    ];
    const fetcher = vi.fn(() => {
      const next = results.shift();
      if (next === undefined) throw new Error("多发了请求");
      return next();
    });
    const off = cache.subscribe("news", fetcher, () => undefined);
    await tick();
    cache.invalidate("news");
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "error", data: "v1" });

    cache.reload("news");
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "v1", refreshing: true, error: null });
    retry.reject(new Error("网络断了"));
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "error", data: "v1", refreshing: false });

    cache.reload("news");
    await tick();
    const twice = cache.snapshot("news");
    expect(twice).toMatchObject({ status: "error", data: "v1" });
    expect(twice.error?.message).toBe("还是断的");
    off();
  });

  it("从没成功过的出错条目重试时回到 loading", async () => {
    const cache = new ResourceCache();
    const retry = deferred<string>();
    const results: (() => Promise<string>)[] = [() => Promise.reject(new Error("磁盘读不出来")), () => retry.promise];
    const fetcher = vi.fn(() => {
      const next = results.shift();
      if (next === undefined) throw new Error("多发了请求");
      return next();
    });
    const off = cache.subscribe("crash:A", fetcher, () => undefined);
    await tick();
    expect(cache.snapshot("crash:A")).toMatchObject({ status: "error", data: undefined });
    cache.reload("crash:A");
    expect(cache.snapshot("crash:A")).toMatchObject({ status: "loading", data: undefined });
    retry.resolve("v2");
    await tick();
    expect(cache.snapshot("crash:A")).toMatchObject({ status: "ready", data: "v2" });
    off();
  });

  it("reloadWith 只这一次换用给定的 fetcher，之后的失效重取回到订阅时的 fetcher", async () => {
    const cache = new ResourceCache();
    const regular = vi.fn(() => Promise.resolve("常规"));
    const once = vi.fn(() => Promise.resolve("立即重试"));
    const off = cache.subscribe("news", regular, () => undefined);
    await tick();
    cache.reloadWith("news", once);
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "常规", refreshing: true });
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "立即重试", refreshing: false });
    cache.invalidate("news");
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "常规" });
    expect(regular).toHaveBeenCalledTimes(2);
    expect(once).toHaveBeenCalledTimes(1);
    off();
    expect(() => new ResourceCache().reloadWith("nope", once)).toThrow("还没有被订阅过");
  });

  it("reloadWith 发出后，先前那次请求晚到的结果丢弃", async () => {
    const cache = new ResourceCache();
    const stale = deferred<string>();
    const off = cache.subscribe("news", () => stale.promise, () => undefined);
    cache.reloadWith("news", () => Promise.resolve("新"));
    await tick();
    stale.resolve("旧");
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "新" });
    off();
  });
});

describe("资源缓存：后台重读", () => {
  it("手上没有在途请求：重取一次，期间保留旧数据，回来后换成新的", async () => {
    const cache = new ResourceCache();
    const next = deferred<string>();
    const fetcher = vi.fn<() => Promise<string>>().mockResolvedValueOnce("v1").mockReturnValueOnce(next.promise);
    const off = cache.subscribe("mods:A", fetcher, () => undefined);
    await tick();

    cache.refresh("mods:A");
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(cache.snapshot("mods:A")).toMatchObject({ status: "ready", data: "v1", refreshing: true });
    next.resolve("v2");
    await tick();
    expect(cache.snapshot("mods:A")).toMatchObject({ status: "ready", data: "v2", refreshing: false });
    off();
  });

  it("初次加载还在路上：不再发请求，也不作废它，结果照常采纳", async () => {
    const cache = new ResourceCache();
    const first = deferred<string>();
    const fetcher = vi.fn(() => first.promise);
    const off = cache.subscribe("mods:A", fetcher, () => undefined);

    cache.refresh("mods:A");
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(cache.snapshot("mods:A").status).toBe("loading");
    first.resolve("v1");
    await tick();
    expect(cache.snapshot("mods:A")).toMatchObject({ status: "ready", data: "v1" });
    off();
  });

  it("后台重取还在路上时同样搭它的车；reload 才作废它", async () => {
    const cache = new ResourceCache();
    const [second, third] = [deferred<string>(), deferred<string>()];
    const fetcher = vi.fn<() => Promise<string>>().mockResolvedValueOnce("v1").mockReturnValueOnce(second.promise).mockReturnValueOnce(third.promise);
    const off = cache.subscribe("mods:A", fetcher, () => undefined);
    await tick();

    cache.refresh("mods:A");
    cache.refresh("mods:A");
    expect(fetcher).toHaveBeenCalledTimes(2);
    cache.reload("mods:A");
    expect(fetcher).toHaveBeenCalledTimes(3);
    second.resolve("过期");
    third.resolve("v3");
    await tick();
    expect(cache.snapshot("mods:A")).toMatchObject({ status: "ready", data: "v3" });
    off();
  });

  it("没有订阅过的 key 是调用方的错：直接报错；条件查询的 refresh 同样不许调", async () => {
    expect(() => new ResourceCache().refresh("nope")).toThrow("还没有被订阅过");
    const cache = new ResourceCache();
    let result: ResourceResult<number> | null = null;
    function Off() {
      result = useResource<number>(null, () => Promise.resolve(1), cache);
      return null;
    }
    render(<Off />);
    await tick();
    expect(() => (result as unknown as ResourceResult<number>).refresh()).toThrow("未启用的查询不能重读");
  });
});

describe("资源缓存：只看不取", () => {
  /** 渲染一个只看 key 的组件，返回它每次渲染读到的值。 */
  function peek(cache: ResourceCache, key: string) {
    const seen: (string | undefined)[] = [];
    function Peek() {
      seen.push(usePeekResource<string>(key, cache));
      return null;
    }
    const view = render(<Peek />);
    return { seen, latest: () => seen[seen.length - 1], unmount: () => view.unmount() };
  }

  it("只看的一方不发请求、不建条目：没人取过时读到 undefined，之后第一个订阅者照常发起请求", async () => {
    const cache = new ResourceCache();
    const fetcher = vi.fn(() => Promise.resolve("有新版本 2.1"));
    const looking = peek(cache, "modpack-update:生存");
    await tick();
    expect(looking.latest()).toBeUndefined();
    expect(fetcher).not.toHaveBeenCalled();
    expect(() => cache.reload("modpack-update:生存")).toThrow("还没有被订阅过");

    const off = cache.subscribe("modpack-update:生存", fetcher, () => undefined);
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(1);
    off();
    looking.unmount();
  });

  it("别处取到数据后看的一方跟着收到；没人订阅了也照样留着可看", async () => {
    const cache = new ResourceCache();
    const looking = peek(cache, "modpack-update:生存");
    await tick();
    const off = cache.subscribe("modpack-update:生存", () => Promise.resolve("有新版本 2.1"), () => undefined);
    await tick();
    expect(looking.latest()).toBe("有新版本 2.1");
    off();
    await tick();
    expect(looking.latest()).toBe("有新版本 2.1");
    expect(cache.snapshot("modpack-update:生存")).toMatchObject({ status: "ready", data: "有新版本 2.1" });
    looking.unmount();
  });

  it("失效后读到的是失效后的状态：没人订阅的条目丢掉、看的一方读到 undefined，且不因它重取；有人订阅的重取完换成新数据", async () => {
    const cache = new ResourceCache();
    let n = 0;
    const fetcher = vi.fn(() => Promise.resolve(`第 ${++n} 次`));

    const offIdle = cache.subscribe("modpack-update:生存", fetcher, () => undefined);
    await tick();
    offIdle();
    const idle = peek(cache, "modpack-update:生存");
    await tick();
    expect(idle.latest()).toBe("第 1 次");
    cache.invalidate("modpack-update");
    await tick();
    expect(idle.latest()).toBeUndefined();
    expect(fetcher).toHaveBeenCalledTimes(1);
    idle.unmount();

    const offWatched = cache.subscribe("modpack-update:创造", fetcher, () => undefined);
    await tick();
    const watched = peek(cache, "modpack-update:创造");
    await tick();
    expect(watched.latest()).toBe("第 2 次");
    cache.invalidate("modpack-update");
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(3);
    expect(watched.latest()).toBe("第 3 次");
    offWatched();
    watched.unmount();
  });
});

describe("资源缓存：出错的条目没人看了就丢掉，再有人要时重新请求", () => {
  /** 让出一个宏任务：出错条目的清理排在这之后。 */
  const macrotask = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

  /** 依次给出这些结果；多发一次请求直接报错。 */
  function scripted(results: (() => Promise<string>)[]) {
    return vi.fn(() => {
      const next = results.shift();
      if (next === undefined) throw new Error("多发了请求");
      return next();
    });
  }

  it("断网时看过的页面：最后一个订阅者走后丢掉出错的条目，恢复联网后再进来重新请求", async () => {
    const cache = new ResourceCache();
    const fetcher = scripted([() => Promise.reject(new Error("网络断了")), () => Promise.resolve("恢复后的资讯")]);
    const off = cache.subscribe("news", fetcher, () => undefined);
    await tick();
    expect(cache.snapshot("news")).toMatchObject({ status: "error", data: undefined });
    off();
    await macrotask();

    const again = cache.subscribe("news", fetcher, () => undefined);
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(cache.snapshot("news")).toMatchObject({ status: "ready", data: "恢复后的资讯", error: null });
    again();
  });

  it("订阅者在请求还没回来时就走了：失败晚到后同样丢掉，下次再要时重新请求", async () => {
    const cache = new ResourceCache();
    const offline = deferred<string>();
    const fetcher = scripted([() => offline.promise, () => Promise.resolve("v2")]);
    const off = cache.subscribe("mods:生存", fetcher, () => undefined);
    off();
    offline.reject(new Error("网络断了"));
    await tick();
    await macrotask();

    const again = cache.subscribe("mods:生存", fetcher, () => undefined);
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(cache.snapshot("mods:生存")).toMatchObject({ status: "ready", data: "v2" });
    again();
  });

  it("同一轮里退订再订阅（组件交接）不重新请求，条目留着；之后也不会反复请求", async () => {
    const cache = new ResourceCache();
    const fetcher = scripted([() => Promise.reject(new Error("网络断了"))]);
    const off = cache.subscribe("crash:生存", fetcher, () => undefined);
    await tick();
    off();
    const next = cache.subscribe("crash:生存", fetcher, () => undefined);
    for (let i = 0; i < 3; i++) await macrotask();
    expect(fetcher).toHaveBeenCalledTimes(1);
    const snap = cache.snapshot("crash:生存");
    expect(snap.status).toBe("error");
    expect(snap.error?.message).toBe("网络断了");
    next();
  });

  it("React 里换一个组件接着看同一个 key（同一次提交里卸载旧的、挂上新的）：不重新请求，仍显示原错误", async () => {
    const cache = new ResourceCache();
    const fetcher = scripted([() => Promise.reject(new Error("磁盘读不出来"))]);
    const seen: ResourceResult<string>[] = [];
    function Probe() {
      seen.push(useResource("log:生存", fetcher, cache));
      return null;
    }
    const view = render(<Probe key="overview" />);
    await tick();
    view.rerender(<Probe key="logs" />);
    for (let i = 0; i < 3; i++) await macrotask();
    expect(fetcher).toHaveBeenCalledTimes(1);
    const last = seen[seen.length - 1];
    expect(last.status).toBe("error");
    expect(last.error?.message).toBe("磁盘读不出来");
    view.unmount();
  });

  it("没出错的条目没人看了照常留着，再订阅直接用缓存", async () => {
    const cache = new ResourceCache();
    const fetcher = scripted([() => Promise.resolve("v1")]);
    const off = cache.subscribe("content:生存", fetcher, () => undefined);
    await tick();
    off();
    await macrotask();
    const again = cache.subscribe("content:生存", fetcher, () => undefined);
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(cache.snapshot("content:生存")).toMatchObject({ status: "ready", data: "v1" });
    again();
  });

  it("命令式 read 失败后没人订阅：同样丢掉，之后订阅的页面重新请求而不是拿到这次的错误", async () => {
    const cache = new ResourceCache();
    const fetcher = scripted([() => Promise.reject(new Error("网络断了")), () => Promise.resolve("v2")]);
    await expect(cache.read("plan:生存", fetcher)).rejects.toThrow("网络断了");
    await macrotask();
    const off = cache.subscribe("plan:生存", fetcher, () => undefined);
    await tick();
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(cache.snapshot("plan:生存")).toMatchObject({ status: "ready", data: "v2" });
    off();
  });
});
