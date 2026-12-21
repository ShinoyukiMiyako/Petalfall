// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, type CanvasStub } from "../../art/illustrations/test-canvas";
import { render, startFrameClock, stubMatchMedia, type Rendered } from "../../test/dom";
import { RemoteImageProvider } from "../../ui/remote-image";
import { ShotFull, ShotThumb } from "./ShotImage";

const FULL = "http://petalfall-tex.localhost/shot/" + "ab".repeat(20);
const THUMB = "http://petalfall-tex.localhost/shot-thumb/" + "ab".repeat(20);

let view: Rendered | undefined;
let canvas: CanvasStub;

beforeEach(() => {
  stubMatchMedia(false);
  canvas = stubCanvas();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.stubGlobal(
    "createImageBitmap",
    vi.fn(async (blob: Blob) => ({ width: 480, height: 270, url: await blob.text(), close: vi.fn() })),
  );
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

describe("截图大图", () => {
  it("原图取不到而缩略图取得到时（截图已在资源管理器里删掉，缩略图还在缓存里）显示说明，不画缩略图", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url === FULL ? { ok: false, status: 404, blob: async () => new Blob() } : { ok: true, status: 200, blob: async () => new Blob([url]) })),
    );
    view = render(
      <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
        <ShotFull url={FULL} thumbUrl={THUMB} size={{ width: 1920, height: 1080 }} box={{ width: 960, height: 540 }} failed="无法显示此截图" />
      </RemoteImageProvider>,
    );
    await settle();
    await settle();
    expect(view.container.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("无法显示此截图");
    expect(view.container.querySelector("canvas")).toBeNull();
    expect(canvas.draws).toEqual([]);
  });
});

describe("截图缩略图", () => {
  let observers: { callback: IntersectionObserverCallback; targets: Element[] }[];

  beforeEach(() => {
    observers = [];
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        private entry: (typeof observers)[number];
        constructor(callback: IntersectionObserverCallback) {
          this.entry = { callback, targets: [] };
          observers.push(this.entry);
        }
        observe(target: Element) {
          this.entry.targets.push(target);
        }
        disconnect() {
          this.entry.targets = [];
        }
      },
    );
  });

  /** 缩略图进出（视口外扩 200 px 的）范围。 */
  function intersect(isIntersecting: boolean) {
    act(() => {
      for (const o of observers) for (const target of o.targets) o.callback([{ isIntersecting, target } as IntersectionObserverEntry], {} as IntersectionObserver);
    });
  }

  const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

  function renderThumb() {
    view = render(
      <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
        <ShotThumb url={THUMB} width={320} height={180} />
      </RemoteImageProvider>,
    );
  }

  it("在视口附近停够一小段时间才取图：快速滚过的、停了一下又离开的都不取，离开后再进来重新计时", async () => {
    await startFrameClock();
    const fetchMock = vi.fn((_url: string, _init?: RequestInit) => new Promise<never>(() => undefined));
    vi.stubGlobal("fetch", fetchMock);
    renderThumb();
    intersect(true);
    await advance(100);
    intersect(false);
    await advance(1000);
    expect(fetchMock).not.toHaveBeenCalled();

    intersect(true);
    await advance(100);
    expect(fetchMock).not.toHaveBeenCalled();
    await advance(1000);
    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([THUMB]);
  });

  it("滚出去卸载时，没取完的请求随之中止", async () => {
    await startFrameClock();
    const inits: (RequestInit | undefined)[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init?: RequestInit) => {
        inits.push(init);
        return new Promise<never>(() => undefined);
      }),
    );
    renderThumb();
    intersect(true);
    await advance(1000);
    expect(inits).toHaveLength(1);
    const signal = inits[0]?.signal;
    if (!(signal instanceof AbortSignal)) throw new Error("取缩略图时没有带中止信号");
    expect(signal.aborted).toBe(false);
    act(() => view?.unmount());
    view = undefined;
    expect(signal.aborted).toBe(true);
  });

  it("已缓存的快图不闪扫光骨架、直接以静止画布呈现；滚出重挂时首帧同步命中常驻位图且不再请求", async () => {
    await startFrameClock();
    const fetchMock = vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) }));
    vi.stubGlobal("fetch", fetchMock);
    renderThumb();
    intersect(true);
    await advance(130);
    await advance(0);

    const first = view!.container.querySelector<HTMLElement>("[data-shot-thumb-url]");
    expect(first?.dataset.view).toBe("image");
    expect(first?.querySelector('[class*="shimmer"]')).toBeNull();
    expect(first?.querySelector("canvas")?.className).toContain("canvasStill");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    act(() => view?.unmount());
    view = undefined;

    renderThumb();
    const remounted = view!.container.querySelector<HTMLElement>("[data-shot-thumb-url]");
    expect(remounted?.dataset.view).toBe("image");
    expect(remounted?.querySelector('[class*="shimmer"]')).toBeNull();
    expect(remounted?.querySelector("canvas")?.className).toContain("canvasStill");
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});
