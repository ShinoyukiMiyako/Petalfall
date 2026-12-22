// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, type CanvasStub } from "../art/illustrations/test-canvas";
import { LOADING_DELAY_MS } from "../domain/limits";
import { render, stubMatchMedia, type Rendered } from "../test/dom";
import { RemoteImageProvider } from "./remote-image";
import { isPixelArtThumb, Thumb, THUMB_RADIUS, thumbIconSize, type ThumbSize } from "./Thumb";
import styles from "./Thumb.module.css";

let view: Rendered | undefined;
let canvas: CanvasStub;
let observers: { callback: IntersectionObserverCallback; options: IntersectionObserverInit | undefined; targets: Element[] }[];
let fetchMock: ReturnType<typeof vi.fn>;
let decodeMock: ReturnType<typeof vi.fn>;
let natural = { width: 16, height: 16 };

beforeEach(() => {
  stubMatchMedia(false);
  canvas = stubCanvas();
  observers = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      private entry: (typeof observers)[number];
      constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        this.entry = { callback, options, targets: [] };
        observers.push(this.entry);
      }
      observe(el: Element) {
        this.entry.targets.push(el);
      }
      disconnect() {
        this.entry.targets = [];
      }
    },
  );
  fetchMock = vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) }));
  vi.stubGlobal("fetch", fetchMock);
  decodeMock = vi.fn(async (source: unknown, options?: ImageBitmapOptions) => {
    if (options?.resizeWidth !== undefined) return { width: options.resizeWidth, height: options.resizeHeight, close: vi.fn() };
    void source;
    return { ...natural, close: vi.fn() };
  });
  vi.stubGlobal("createImageBitmap", decodeMock);
  natural = { width: 16, height: 16 };
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
const thumb = () => view?.container.firstElementChild as HTMLElement;

function enterViewport() {
  act(() => {
    for (const o of observers) {
      for (const target of o.targets) o.callback([{ isIntersecting: true, target } as IntersectionObserverEntry], {} as IntersectionObserver);
    }
  });
}

const withResolver = (resolve: (url: string) => Promise<string>, ui: ReactNode) => <RemoteImageProvider resolve={resolve}>{ui}</RemoteImageProvider>;

/**
 * 某条 CSS 动画播完。jsdom 不播 CSS 动画，也没有 AnimationEvent：React 按环境选带不带 webkit 前缀的事件名，
 * 两个都派发；伪元素照浏览器的样子挂在事件上（不是伪元素上的动画为空串）。
 */
function animationEnds(el: Element, pseudoElement: string) {
  act(() => {
    for (const type of ["animationend", "webkitAnimationEnd"]) el.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), { pseudoElement }));
  });
}

describe("判定规则", () => {
  it("像素风：不超过 64 的正方形源图，按 2 倍及以上整数倍放大", () => {
    expect(isPixelArtThumb(16, 16, 32)).toBe(true);
    expect(isPixelArtThumb(16, 16, 48)).toBe(true);
    expect(isPixelArtThumb(32, 32, 96)).toBe(true);
    expect(isPixelArtThumb(16, 16, 40)).toBe(false);
    expect(isPixelArtThumb(64, 64, 64)).toBe(false);
    expect(isPixelArtThumb(32, 32, 48)).toBe(false);
    expect(isPixelArtThumb(128, 128, 96)).toBe(false);
    expect(isPixelArtThumb(16, 32, 64)).toBe(false);
  });

  it("图标档位：边长 ≤ 32 用 16，33-48 用 20，更大用 24", () => {
    expect([32, 40, 44, 48, 64, 96].map((s) => thumbIconSize(s as 32))).toEqual([16, 20, 20, 20, 24, 24]);
  });

  it("每一档的圆角都是 round(边长 × 0.3)", () => {
    const sizes = Object.keys(THUMB_RADIUS).map(Number) as ThumbSize[];
    expect(sizes).toEqual([32, 40, 44, 48, 64, 96]);
    for (const size of sizes) expect(THUMB_RADIUS[size]).toBe(Math.round(size * 0.3));
  });
});

describe("Thumb", () => {
  it("没有图：色相底座 + 类型图标，比例圆角，不需要解析函数、不发请求", () => {
    view = render(<Thumb url={null} kind="resourcepack" hue={210} size={64} />);
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().style.borderRadius).toBe("19px");
    expect(thumb().style.getPropertyValue("--hue")).toBe("210");
    expect(thumb().querySelector("svg")?.getAttribute("width")).toBe("24");
    expect(thumb().getAttribute("aria-hidden")).toBe("true");
    expect(fetchMock).not.toHaveBeenCalled();
    // 一开始就没有图：图标不单独淡入
    expect(thumb().querySelector("svg")?.classList.contains(styles.late)).toBe(false);
  });

  it("44 档：底座 44 见方、圆角 13、类型图标 20", () => {
    view = render(<Thumb url={null} kind="server" hue={120} size={44} />);
    expect([thumb().style.width, thumb().style.height, thumb().style.borderRadius]).toEqual(["44px", "44px", "13px"]);
    expect(thumb().querySelector("svg")?.getAttribute("width")).toBe("20");
  });

  it("有地址却缺少解析函数是装配错误", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    expect(() => render(<Thumb url="https://cdn.modrinth.com/a.png" kind="mod" hue={1} size={32} />)).toThrow("RemoteImageProvider");
  });

  it("进入视口（外扩 200 px）前是静止的占位、不解析；进入后才有扫光，解析、取图并画出像素风图标", async () => {
    const resolve = vi.fn(async (url: string) => `http://petalfall-tex.localhost/thumb/${url.length}`);
    view = render(withResolver(resolve, <Thumb url="https://cdn.modrinth.com/data/x/icon.png" kind="mod" hue={1} size={48} alt="钠" />));
    expect(thumb().dataset.view).toBe("pending");
    expect(observers[0].options?.rootMargin).toBe("200px");
    await settle();
    expect(resolve).not.toHaveBeenCalled();

    enterViewport();
    expect(thumb().dataset.view).toBe("loading");
    await settle();
    // 平台图标只按缩略图登记，后端只认几个图片域名
    expect(resolve).toHaveBeenCalledWith("https://cdn.modrinth.com/data/x/icon.png", "thumb");
    expect(fetchMock).toHaveBeenCalledWith("http://petalfall-tex.localhost/thumb/40", { mode: "cors", signal: expect.any(AbortSignal) });
    expect(thumb().dataset.view).toBe("image");
    expect(thumb().getAttribute("role")).toBe("img");
    expect(thumb().getAttribute("aria-label")).toBe("钠");
    const image = thumb().querySelector("canvas") as HTMLCanvasElement;
    expect(image.dataset.pixel).toBe("true");
    const draw = canvas.draws.at(-1);
    expect(draw?.args).toEqual([0, 0, 16, 16, 0, 0, 48, 48]);
  });

  it("大图解码后缩到显示边长 × dpr × 2 再画，原图立即释放；居中裁成正方形", async () => {
    natural = { width: 512, height: 256 };
    view = render(withResolver(async (u) => u, <Thumb url="https://media.forgecdn.net/a.webp" kind="modpack" hue={1} size={64} />));
    enterViewport();
    await settle();
    expect(thumb().dataset.view).toBe("image");
    expect(decodeMock).toHaveBeenCalledTimes(2);
    expect(decodeMock.mock.calls[1][1]).toEqual({ resizeWidth: 128, resizeHeight: 64, resizeQuality: "high" });
    const original = await decodeMock.mock.results[0].value;
    expect(original.close).toHaveBeenCalledTimes(1);
    expect(thumb().querySelector("canvas")?.dataset.pixel).toBeUndefined();
    expect(canvas.draws.at(-1)?.args).toEqual([32, 0, 64, 64, 0, 0, 64, 64]);
  });

  it("解析失败或 404：回落色相底座 + 类型图标，记一条 warn", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    view = render(withResolver(async () => Promise.reject(new Error("登记失败")), <Thumb url="https://x.test/a.png" kind="shader" hue={40} size={40} inactive />));
    enterViewport();
    await settle();
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().dataset.inactive).toBe("true");
    expect(thumb().querySelector("svg")?.getAttribute("width")).toBe("20");
    // 加载失败才落到回落图形：图标淡入
    expect(thumb().querySelector("svg")?.classList.contains(styles.late)).toBe(true);
    expect(String(warn.mock.calls[0][0])).toContain("https://x.test/a.png");

    view.unmount();
    fetchMock.mockImplementation(async () => ({ ok: false, status: 404, blob: async () => new Blob() }));
    view = render(withResolver(async (u) => u, <Thumb url="https://x.test/b.png" kind="news" hue={40} size={96} />));
    enterViewport();
    await settle();
    expect(thumb().dataset.view).toBe("fallback");
    expect(String(warn.mock.calls.at(-1)?.[1])).toContain("HTTP 404");
  });

  describe("登记过的图取图答 404", () => {
    const ICON = "https://cdn.modrinth.com/data/x/icon.png";
    const TARGET = "http://petalfall-tex.localhost/thumb/x";
    const answer = (status: number) => ({ ok: status === 200, status, blob: async () => new Blob() });

    it("重新登记再取一次，取到就照常显示，不经过回落图形", async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
      const resolve = vi.fn(async () => TARGET);
      fetchMock.mockResolvedValueOnce(answer(404));
      view = render(withResolver(resolve, <Thumb url={ICON} kind="mod" hue={1} size={48} />));
      enterViewport();
      await settle();
      expect(resolve.mock.calls).toEqual([
        [ICON, "thumb"],
        [ICON, "thumb", true],
      ]);
      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([TARGET, TARGET]);
      expect(thumb().dataset.view).toBe("image");
      expect(warn).not.toHaveBeenCalled();
    });

    it("第二次还是 404 就回落，不再取第三次", async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
      const resolve = vi.fn(async () => TARGET);
      fetchMock.mockImplementation(async () => answer(404));
      view = render(withResolver(resolve, <Thumb url={ICON} kind="mod" hue={1} size={48} />));
      enterViewport();
      await settle();
      await settle();
      expect(resolve).toHaveBeenCalledTimes(2);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      expect(thumb().dataset.view).toBe("fallback");
      expect(String(warn.mock.calls.at(-1)?.[1])).toContain("HTTP 404");
    });

    it("别的错误与原样使用的地址不重试", async () => {
      vi.spyOn(console, "warn").mockImplementation(() => undefined);
      const resolve = vi.fn(async () => TARGET);
      fetchMock.mockImplementation(async () => answer(500));
      view = render(withResolver(resolve, <Thumb url={ICON} kind="mod" hue={1} size={48} />));
      enterViewport();
      await settle();
      expect(resolve).toHaveBeenCalledTimes(1);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      view.unmount();
      resolve.mockClear();
      fetchMock.mockClear();
      fetchMock.mockImplementation(async () => answer(404));
      view = render(withResolver(resolve, <Thumb url={TARGET} kind="mod" hue={1} size={48} />));
      enterViewport();
      await settle();
      expect(resolve).toHaveBeenCalledTimes(1);
      expect(fetchMock).toHaveBeenCalledTimes(1);
      expect(thumb().dataset.view).toBe("fallback");
    });
  });

  it("光带：进入加载态才有；图到了不同帧消失，标成淡出留到 ::before 上的淡出播完才摘掉", async () => {
    view = render(withResolver(async (u) => u, <Thumb url="https://cdn.modrinth.com/data/x/icon.png" kind="mod" hue={1} size={48} />));
    // 视口外的静止占位没有光带
    expect(thumb().hasAttribute("data-shimmer")).toBe(false);
    enterViewport();
    expect(thumb().dataset.shimmer).toBe("run");
    await settle();
    expect(thumb().dataset.view).toBe("image");
    expect(thumb().dataset.shimmer).toBe("fading");

    // 图片自己的淡入冒上来、::after 内描边上的事件都不算
    animationEnds(thumb().querySelector("canvas") as HTMLCanvasElement, "");
    animationEnds(thumb(), "::after");
    expect(thumb().dataset.shimmer).toBe("fading");

    animationEnds(thumb(), "::before");
    expect(thumb().hasAttribute("data-shimmer")).toBe(false);
  });

  it("光带：加载失败落到回落图形时同样淡出；本来就没有图的从头到尾没有光带", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    view = render(withResolver(async () => Promise.reject(new Error("登记失败")), <Thumb url="https://x.test/a.png" kind="shader" hue={40} size={40} />));
    enterViewport();
    expect(thumb().dataset.shimmer).toBe("run");
    await settle();
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().dataset.shimmer).toBe("fading");
    view.unmount();

    view = render(<Thumb url={null} kind="resourcepack" hue={210} size={64} />);
    enterViewport();
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().hasAttribute("data-shimmer")).toBe(false);
  });

  it("正显示回落图形时来了地址、图很快就到：不经过加载态与光带，图直接在底座上淡入；图标还是同一个节点原地淡出，淡完才摘掉", async () => {
    const tree = (url: string | null) => withResolver(async (u) => u, <Thumb url={url} kind="server" hue={120} size={40} />);
    view = render(tree(null));
    enterViewport();
    const icon = thumb().querySelector("svg") as SVGSVGElement;
    expect(thumb().dataset.view).toBe("fallback");

    view.rerender(tree("data:image/png;base64,AAAA"));
    // 地址刚来、图还没到：色相底座与图标留着，不切到灰色骨架
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().hasAttribute("data-shimmer")).toBe(false);
    expect(thumb().querySelector("svg")).toBe(icon);
    expect(icon.classList.contains(styles.leaving)).toBe(false);

    await settle();
    expect(thumb().dataset.view).toBe("image");
    expect(thumb().hasAttribute("data-shimmer")).toBe(false);
    const image = thumb().querySelector("canvas") as HTMLCanvasElement;
    expect(image).not.toBeNull();
    // 图标排在图片后面、叠在上面淡出，与图片的淡入交叉
    expect(thumb().querySelector("svg")).toBe(icon);
    expect(image.nextElementSibling).toBe(icon);
    expect(icon.classList.contains(styles.leaving)).toBe(true);

    // 图片淡入播完不算，图标自己的淡出播完才摘
    animationEnds(image, "");
    expect(thumb().querySelector("svg")).toBe(icon);
    animationEnds(icon, "");
    expect(thumb().querySelector("svg")).toBeNull();
  });

  it("留住底座等图超过加载延迟：转入加载态扫光，图标淡出；之后加载失败落回回落图形时图标淡入", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      vi.spyOn(console, "warn").mockImplementation(() => undefined);
      let fail: (error: Error) => void = () => {
        throw new Error("解析函数还没被调用");
      };
      const resolver = () => new Promise<string>((_, reject) => (fail = reject));
      const tree = (url: string | null) => withResolver(resolver, <Thumb url={url} kind="server" hue={120} size={40} />);
      view = render(tree(null));
      enterViewport();
      view.rerender(tree("https://x.test/favicon.png"));

      await act(() => vi.advanceTimersByTimeAsync(LOADING_DELAY_MS - 1));
      expect(thumb().dataset.view).toBe("fallback");
      expect(thumb().hasAttribute("data-shimmer")).toBe(false);

      await act(() => vi.advanceTimersByTimeAsync(1));
      expect(thumb().dataset.view).toBe("loading");
      expect(thumb().dataset.shimmer).toBe("run");
      const icon = thumb().querySelector("svg") as SVGSVGElement;
      expect(icon.classList.contains(styles.leaving)).toBe(true);

      fail(new Error("离线"));
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(thumb().dataset.view).toBe("fallback");
      // 淡到一半的那个节点接着用，换成淡入
      expect(thumb().querySelector("svg")).toBe(icon);
      expect(icon.classList.contains(styles.late)).toBe(true);
      expect(icon.classList.contains(styles.leaving)).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("留住底座等图的那段里加载失败：图标一直在，不重播淡入", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const tree = (url: string | null) => withResolver(async () => Promise.reject(new Error("离线")), <Thumb url={url} kind="server" hue={120} size={40} />);
    view = render(tree(null));
    enterViewport();
    const icon = thumb().querySelector("svg") as SVGSVGElement;
    view.rerender(tree("https://x.test/favicon.png"));
    await settle();
    expect(thumb().dataset.view).toBe("fallback");
    expect(thumb().querySelector("svg")).toBe(icon);
    expect(icon.classList.contains(styles.late)).toBe(false);
    expect(icon.classList.contains(styles.leaving)).toBe(false);
  });

  it("挂载时就有地址的照旧：进视口就是加载态扫光，不留回落图形", () => {
    view = render(withResolver(() => new Promise<string>(() => undefined), <Thumb url="https://x.test/a.png" kind="mod" hue={1} size={40} />));
    expect(thumb().dataset.view).toBe("pending");
    enterViewport();
    expect(thumb().dataset.view).toBe("loading");
    expect(thumb().dataset.shimmer).toBe("run");
    expect(thumb().querySelector("svg")).toBeNull();
  });

  it("样式：光带挂在 ::before 的标记上，淡出时横扫的那条只暂停不换名、再叠一条退场补间的淡出；减少动画时没有光带、淡出照播", () => {
    const css = readFileSync(resolve(__dirname, "Thumb.module.css"), "utf8");
    const body = (selector: string) => {
      const at = css.indexOf(`${selector} {`);
      if (at < 0) throw new Error(`Thumb.module.css 里没有 ${selector}`);
      return css.slice(at, css.indexOf("}", at));
    };
    const run = "shimmer var(--sk-loop-shimmer) linear infinite";
    expect(body(".thumb[data-shimmer]::before")).toContain(`animation: ${run};`);
    // 同名同位：浏览器按名字认出还是那一条，保留播放进度，光带停在淡出开始那一刻的位置而不是跳回起点
    expect(body('.thumb[data-shimmer="fading"]::before').replace(/\s+/g, " ")).toContain(`animation: ${run} paused, shimmer-out var(--sk-dur-out) var(--sk-ease-in) forwards;`);
    expect(body("@keyframes shimmer-out")).toMatch(/to\s*\{\s*opacity: 0;/);
    expect(body(":global([data-sk-reduced]) .thumb[data-shimmer]::before")).toContain("animation: none;");
    // 减少动画时淡出也要播完一遍（看不见），否则等不到 ::before 上的结束事件，fading 标记一直摘不掉
    expect(body(':global([data-sk-reduced]) .thumb[data-shimmer="fading"]::before')).toContain("animation: shimmer-out var(--sk-dur-out) var(--sk-ease-in) forwards;");
    // 光带不再跟着 data-view="loading" 出没：那样一换形态就同帧消失
    expect(css).not.toContain('[data-view="loading"]::');
  });

  it("样式：失败时底色从骨架淡到色相底座、图标淡入；减少动画时图片淡入缩到 200ms", () => {
    const css = readFileSync(resolve(__dirname, "Thumb.module.css"), "utf8");
    const body = (selector: string) => {
      const at = css.indexOf(`${selector} {`);
      if (at < 0) throw new Error(`Thumb.module.css 里没有 ${selector}`);
      return css.slice(at, css.indexOf("}", at));
    };
    expect(body(".thumb").replace(/\s+/g, " ")).toContain("transition: background-color var(--sk-dur-in) var(--sk-ease-out), opacity var(--sk-dur-hover) var(--sk-ease);");
    expect(body(".late")).toContain("animation: reveal var(--sk-dur-in) var(--sk-ease-out);");
    expect(body(".image")).toContain("animation: reveal var(--sk-dur-reveal) var(--sk-ease-out);");
    expect(body(":global([data-sk-reduced]) .image")).toContain("animation: reveal var(--sk-dur-in) var(--sk-ease-out);");
    // 让位的图标与图片的淡入同一时长同一曲线交叉，绝对定位不占网格的格子，留着底座上的图标色
    const leaving = body(".leaving");
    expect(leaving).toContain("animation: conceal var(--sk-dur-reveal) var(--sk-ease-out) forwards;");
    expect(leaving).toContain("position: absolute;");
    expect(leaving).toContain("color: hsl(var(--hue) var(--sk-hue-glyph-s) var(--sk-hue-glyph-l));");
    expect(body(":global([data-sk-reduced]) .leaving")).toContain("animation: conceal var(--sk-dur-in) var(--sk-ease-out) forwards;");
    expect(body("@keyframes conceal")).toMatch(/to\s*\{\s*opacity: 0;/);
  });
});
