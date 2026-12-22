// @vitest-environment jsdom
// @module-tag heavy-page
// 截图窗口的键盘与焦点：大图的左右方向键只在查看区上生效，打开大图时焦点落在查看区上；批量移走后焦点交给原位置上留下的那一张。
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { instanceFromDto } from "../../domain/adapt";
import type { ScreenshotDto } from "../../ipc/screenshots";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { resources } from "../../state/resource";
import { screenshotsKey } from "../../state/screenshots";
import { keydown, render, setRect, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import type { IpcArgs, IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { MODAL_CLOSE_LABEL } from "../../ui/Modal";
import { useInstanceOps } from "./ops";
import { shotMoment } from "./shots-copy";
import { ShotsCard } from "./ShotsCard";
import { ShotsModal, type ShotsModalStart } from "./ShotsModal";
import styles from "./shots.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 11, 14, 21, 40, 0).getTime();
const MINUTE = 60_000;

let shots: ScreenshotDto[];
/** 不为 null 时列表请求挂在它上面，由用例决定什么时候回来。 */
let listing: Deferred<ScreenshotDto[]> | null;

/** 同一天里每分钟一张，新的在前。 */
function seed(count: number): ScreenshotDto[] {
  return Array.from({ length: count }, (_, i) => ({
    file_name: `shot-${i}.png`,
    size_bytes: 2_000_000,
    taken_at: NOW - i * MINUTE,
    key: String(i).padStart(40, "0"),
    width: 1920,
    height: 1080,
  }));
}

function Providers({ children, reduced = false }: { children: ReactNode; reduced?: boolean }) {
  return (
    <AppearanceProvider initial={reduced ? { ...DEFAULT_APPEARANCE, reduceMotion: true } : DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <OverlayRoot />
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

async function openModal(start: ShotsModalStart, reduced = false) {
  render(
    <Providers reduced={reduced}>
      <ShotsModal instanceId={ID} queryId={ID} start={start} open onClose={() => undefined} />
    </Providers>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

/** 大图的副标题：「第几张 / 共几张 · 尺寸 · 大小」。 */
function subtitle(): string {
  const id = dialog().getAttribute("aria-describedby");
  const el = id === null ? null : document.getElementById(id);
  if (el === null || el.textContent === null) throw new Error("弹窗没有副标题");
  return el.textContent;
}

function button(text: string): HTMLButtonElement {
  // 会换字的按钮把几条文案叠在一格里，看得见的只有标着 data-current 的那条
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.getAttribute("aria-label") === text || b.textContent?.trim() === text || b.querySelector("[data-current]")?.textContent === text,
  );
  if (found === undefined) throw new Error(`弹窗里没有按钮「${text}」`);
  return found;
}

function focused(): HTMLElement {
  const el = document.activeElement;
  if (!(el instanceof HTMLElement)) throw new Error("焦点不在 HTML 元素上");
  return el;
}

const momentOf = (index: number) => shotMoment(NOW - index * MINUTE);

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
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
  // jsdom 不做布局：给网格的滚动容器一个视口高、给网格一个宽度，虚拟列表才画得出行。大图的舞台量出来是 0，不取图
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) {
    return this instanceof HTMLElement && this.className.includes("gridInner") ? 900 : 0;
  });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(function (this: Element) {
    return this instanceof HTMLElement && this.className.includes("gridScroller") ? 600 : 0;
  });
  shots = seed(3);
  listing = null;
  bootOverrides(ipc, { instances: [instanceDto(ID)] });
  ipc.overrides.set("list_screenshots", () => (listing === null ? shots.map((s) => ({ ...s })) : listing.promise));
  ipc.overrides.set("trash_screenshots", (args: IpcArgs) => {
    const names = args.fileNames as string[];
    const before = shots.length;
    shots = shots.filter((s) => !names.includes(s.file_name));
    return before - shots.length;
  });
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  resources.clear();
  vi.unstubAllGlobals();
});

describe("截图窗口：大图", () => {
  it("打开大图时焦点落在查看区上，左右方向键在这里前后翻；焦点在底栏按钮上或带修饰键时不翻", async () => {
    await openModal({ kind: "view", fileName: "shot-1.png" });
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
    const viewer = focused();
    expect(viewer).not.toBe(dialog());
    expect(dialog().contains(viewer)).toBe(true);

    keydown(viewer, "ArrowRight");
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);
    // 翻页不重挂查看区，焦点还在原处，接着按还能翻
    expect(focused()).toBe(viewer);

    keydown(button("打开所在文件夹"), "ArrowLeft");
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);

    keydown(viewer, "ArrowLeft", { altKey: true });
    await flush();
    expect(subtitle()).toMatch(/^3 \/ 3 · /);

    keydown(viewer, "ArrowLeft");
    await flush();
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
  });
});

describe("截图窗口：照片展开和返回", () => {
  const thumbBox = { left: 80, top: 112, width: 208, height: 117 };
  const fullBox = { left: 260, top: 72, width: 250, height: 500 };
  const flight = () => document.querySelector<HTMLElement>("[data-shot-flight]");

  beforeEach(() => {
    shots[0] = { ...shots[0], width: 800, height: 1600 };
    vi.stubGlobal("IntersectionObserver", class {
      constructor(private callback: IntersectionObserverCallback) {}
      observe() { this.callback([{ isIntersecting: true } as IntersectionObserverEntry], this as unknown as IntersectionObserver); }
      disconnect() {}
    });
    vi.stubGlobal("fetch", vi.fn((url: string) => url.includes("/shot-thumb/")
      ? Promise.resolve({ ok: true, blob: async () => new Blob() })
      : new Promise<never>(() => undefined)));
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 240, height: 480, close: vi.fn() })));
    vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(function (this: Element) {
      if (this.className.includes("gridScroller")) return 600;
      return this.className.includes("stage") ? 500 : 0;
    });
    vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) {
      return this.classList.contains(styles.gridInner) || this.classList.contains(styles.stage) || this.classList.contains(styles.row) ? 900 : 0;
    });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.hasAttribute("data-shot-full")) return new DOMRect(fullBox.left, fullBox.top, fullBox.width, fullBox.height);
      return new DOMRect(0, 0, 1024, 700);
    });
  });

  async function loadedThumb(reduced = false) {
    await openModal({ kind: "grid" }, reduced);
    await act(() => vi.advanceTimersByTimeAsync(150));
    const tile = button(`查看 ${momentOf(0)} 的截图`);
    const thumb = tile.querySelector<HTMLElement>('[data-view="image"]');
    if (thumb === null) throw new Error("缩略图未加载");
    setRect(thumb, thumbBox);
    return { tile, thumb };
  }

  it("原图还没回来时用完整的缩略位图展开，立即返回也落到原来那一格", async () => {
    const { tile, thumb } = await loadedThumb();
    act(() => tile.click());
    const outbound = flight();
    expect(outbound?.style.left).toBe("260px");
    expect(outbound?.style.width).toBe("250px");
    expect(outbound?.style.transform).toContain("translateX(-180px) translateY(40px)");
    expect(outbound?.querySelector("canvas")?.height).toBe(480);
    expect(thumb.closest("[inert]")).not.toBeNull();
    expect(dialog().querySelector("[data-shot-full]")?.hasAttribute("data-shot-in-flight")).toBe(true);
    if (outbound === null) throw new Error("没有展开中的照片");
    setRect(outbound, { left: 150, top: 91, width: 228, height: 260 });

    act(() => button("全部截图").click());
    expect(flight()?.style.left).toBe("80px");
    expect(flight()?.style.width).toBe("208px");
    expect(flight()?.style.transform).toContain("translateX(70px) translateY(-21px)");
    expect(thumb.closest("[inert]")).toBeNull();
    expect(focused()).toBe(tile);
  });

  it("翻到视口外的另一张时回到网格，只淡化，不飞向旧缩略图", async () => {
    const { tile } = await loadedThumb();
    const nextThumb = button(`查看 ${momentOf(1)} 的截图`).querySelector<HTMLElement>('[data-view="image"]');
    if (nextThumb === null) throw new Error("下一张缩略图未加载");
    setRect(nextThumb, { ...thumbBox, top: -thumbBox.height });
    act(() => tile.click());
    expect(flight()).not.toBeNull();
    act(() => button("下一张").click());
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
    act(() => button("全部截图").click());
    expect(flight()).toBeNull();
    expect(focused().getAttribute("aria-label")).toBe(`查看 ${momentOf(1)} 的截图`);
  });

  it("减少动画时打开与返回都不移动照片", async () => {
    const { tile } = await loadedThumb(true);
    act(() => tile.click());
    expect(subtitle()).toMatch(/^1 \/ 3 · /);
    expect(flight()).toBeNull();
    act(() => button("全部截图").click());
    expect(flight()).toBeNull();
    expect(focused()).toBe(tile);
  });

  it("从概览打开大图，翻阅后关闭时照片回到当前这一张，焦点还给打开窗口的按钮", async () => {
    function CardFixture() {
      const ops = useInstanceOps(instanceFromDto(instanceDto(ID), { pins: [], busyTaskInstanceIds: new Set() }));
      return <ShotsCard instanceId={ID} queryId={ID} ops={ops} />;
    }
    render(<Providers><CardFixture /></Providers>);
    await flush();
    await act(() => vi.advanceTimersByTimeAsync(150));
    const tiles = [0, 1].map((index) => {
      const el = document.querySelector<HTMLButtonElement>(`button[aria-label="查看 ${momentOf(index)} 的截图"]`);
      if (el === null) throw new Error("概览没有这一张缩略图");
      const thumb = el.querySelector<HTMLElement>('[data-view="image"]');
      if (thumb === null) throw new Error("概览的缩略图还未加载");
      setRect(thumb, { ...thumbBox, left: thumbBox.left + index * 225 });
      return el;
    });
    act(() => {
      tiles[0].focus();
      tiles[0].click();
    });
    expect(flight()?.style.left).toBe("260px");
    act(() => button("下一张").click());
    await flush();
    act(() => button(MODAL_CLOSE_LABEL).click());
    expect(flight()?.style.left).toBe("305px");
    expect(focused()).toBe(tiles[0]);
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(document.querySelector(`.${styles.flightLayer}`)).toBeNull();
    expect(document.querySelector("[data-shot-in-flight]")).toBeNull();
    expect(focused()).toBe(tiles[0]);
  });
});

describe("截图窗口：标题行的「选择」", () => {
  const selecting = () => dialog().querySelector(`.${styles.gridInner}`)?.hasAttribute("data-selecting");

  it("进多选后一张没选也留在多选里，点图是勾选；「完成」清空勾选并退出，点图又是打开大图", async () => {
    await openModal({ kind: "grid" });
    expect(selecting()).toBe(false);

    act(() => button("选择").click());
    expect(selecting()).toBe(true);
    expect(dialog().textContent).toContain("已选 0 张");
    expect(button("移至回收站").disabled).toBe(true);

    const tile = button(`选择 ${momentOf(1)} 的截图`);
    act(() => tile.click());
    expect(tile.getAttribute("aria-pressed")).toBe("true");
    expect(dialog().textContent).toContain("已选 1 张");
    expect(button("移至回收站").disabled).toBe(false);

    act(() => button("取消选择").click());
    expect(dialog().textContent).toContain("已选 0 张");
    expect(selecting()).toBe(true);

    act(() => tile.click());
    act(() => button("完成").click());
    expect(selecting()).toBe(false);
    expect(dialog().textContent).not.toContain("已选");
    act(() => button(`查看 ${momentOf(1)} 的截图`).click());
    expect(subtitle()).toMatch(/^2 \/ 3 · /);
    expect(() => button("选择")).toThrow();
  });

  it("没有截图时不给「选择」", async () => {
    shots = [];
    await openModal({ kind: "grid" });
    expect(() => button("选择")).toThrow();
  });
});

describe("截图窗口：批量移至回收站", () => {
  it("移走后焦点交给原位置上留下的那一张：等重读的列表回来再交，它挪到上一行也照样交到", async () => {
    shots = seed(8);
    await openModal({ kind: "grid" });
    // 一行 4 张：第一行是 0 到 3。移走第一行末尾的 3，原位置上留下的是 4，重读之后它挪进第一行
    const check = dialog().querySelector<HTMLElement>(`[role="checkbox"][aria-label="选择 ${momentOf(3)} 的截图"]`);
    if (check === null) throw new Error("网格里没有第 4 张的复选框");
    act(() => check.click());
    await flush();

    listing = deferred<ScreenshotDto[]>();
    const trash = button("移至回收站");
    act(() => {
      trash.focus();
      trash.click();
    });
    await flush();
    expect(callsOf(ipc, "trash_screenshots").map((args) => args.fileNames)).toEqual([["shot-3.png"]]);

    listing.resolve(shots.map((s) => ({ ...s })));
    await flush();
    expect(focused().getAttribute("aria-label")).toBe(`查看 ${momentOf(4)} 的截图`);
  });

  it("移走后，列表里别的实例也重读截图：它们可能共用同一个截图文件夹", async () => {
    ipc.overrides.set("list_instances", () => [instanceDto(ID), instanceDto("樱花创造")]);
    await openModal({ kind: "view", fileName: "shot-1.png" });
    let reads = 0;
    const stop = resources.subscribe(
      screenshotsKey("樱花创造"),
      async () => (reads += 1),
      () => undefined,
    );
    await flush();
    expect(reads).toBe(1);

    act(() => button("移至回收站").click());
    await flush();
    expect(callsOf(ipc, "trash_screenshots")).toEqual([{ id: ID, fileNames: ["shot-1.png"] }]);
    expect(reads).toBe(2);
    stop();
  });
});
