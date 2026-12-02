// @vitest-environment jsdom
import { MotionConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { NO_ART, setArtStatus } from "../../mc/art";
import { clearArtCache } from "../../mc/useArt";
import { render, stubMatchMedia, type Rendered } from "../../test/dom";
import { stubCanvas, type CanvasStub } from "../illustrations/test-canvas";
import { AccountAvatar } from "./AccountAvatar";
import { AccountFigure } from "./AccountFigure";
import { REST_POSE } from "./figure3d";
import type { SkinSource } from "./layout";
import { skinFigureCanvas, type LoadedSkin } from "./render";
import { mannequinFigure } from "./test-mannequin";
import { useSkin } from "./useSkin";

/** 转动中现画的每一帧的 yaw（默认姿态贴缓存位图，不经过这里）。 */
const painted = vi.hoisted((): number[] => []);
vi.mock("./render", async (orig) => {
  const mod = await orig<typeof import("./render")>();
  return {
    ...mod,
    paintSkinFigure: (...args: Parameters<typeof mod.paintSkinFigure>) => {
      painted.push(args[2].yaw);
      mod.paintSkinFigure(...args);
    },
  };
});

const REMOTE = { kind: "remote", sha1: "ee".repeat(20), model: "wide", hat: true } as const;

let view: Rendered | undefined;
let canvas: CanvasStub;
let frames: Map<number, FrameRequestCallback>;
let nextFrame: number;
let clock: number;
/** 最近一次取到的皮肤位图与披风位图；取图替身按地址里的 /cape/ 区分，披风尺寸由 capeSize 定。 */
let bitmap: { width: number; height: number } | null;
let capeBitmap: { width: number; height: number; url: string } | null;
let capeSize: { width: number; height: number };
let fetchMock: Mock<(url: string) => Promise<unknown>>;

/** 跑完当前排队的一帧；jsdom 没有 requestAnimationFrame，帧由测试手动推进。 */
function runFrame(ms = 16) {
  clock += ms;
  const pending = [...frames.values()];
  frames.clear();
  act(() => {
    for (const callback of pending) callback(clock);
  });
}

beforeEach(() => {
  stubMatchMedia(false);
  canvas = stubCanvas();
  frames = new Map();
  nextFrame = 1;
  clock = 1000;
  bitmap = null;
  capeBitmap = null;
  capeSize = { width: 64, height: 32 };
  vi.stubGlobal("navigator", { userAgent: "Windows" });
  fetchMock = vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) }));
  vi.stubGlobal("fetch", fetchMock);
  vi.stubGlobal(
    "createImageBitmap",
    vi.fn(async (blob: Blob) => {
      const url = await blob.text();
      if (url.includes("/cape/")) {
        capeBitmap = { ...capeSize, url };
        return capeBitmap;
      }
      bitmap = { width: 64, height: 64 };
      return bitmap;
    }),
  );
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    const id = nextFrame++;
    frames.set(id, callback);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  HTMLCanvasElement.prototype.setPointerCapture = vi.fn();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  setArtStatus(NO_ART);
  clearArtCache();
  vi.unstubAllGlobals();
});

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

const spinCanvas = () => view?.container.querySelector<HTMLCanvasElement>('canvas[data-tauri-drag-region="false"]') ?? null;

function requireCanvas() {
  const element = spinCanvas();
  if (element === null) throw new Error("没有可拖动的立绘画布");
  return element;
}

/** 派发一个指针事件；给了 at 时把事件时刻定在这一毫秒（估算松手速度用的是事件时刻）。 */
function pointer(type: string, clientX: number, init: PointerEventInit = {}, at?: number) {
  const event = new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, button: 0, clientX, ...init });
  if (at !== undefined) Object.defineProperty(event, "timeStamp", { value: at });
  act(() => {
    requireCanvas().dispatchEvent(event);
  });
}

const figure = (extra: { interactive?: boolean; label?: string } = { interactive: true }) => <AccountFigure uuid="u1" skin={REMOTE} scale={6} {...extra} />;

async function mount(ui: ReactNode = figure()) {
  view = render(ui);
  await settle();
}

const onDisplay = () => canvas.draws.filter((d) => d.canvas === spinCanvas());
const cachedDrawn = () => onDisplay().filter((d) => d.source === skinFigureCanvas(loaded(), 6, 1));

function loaded(): LoadedSkin {
  if (bitmap === null) throw new Error("皮肤还没取到");
  return { bitmap: bitmap as ImageBitmap, format: "modern", hat: true, model: "wide", cape: null };
}

/** 按下、拖动 dx，再推进一帧把这次姿态画出来。 */
function dragBy(dx: number) {
  pointer("pointerdown", 100);
  pointer("pointermove", 100 + dx);
  runFrame();
}

describe("AccountFigure：可拖动的立绘", () => {
  it("没传 interactive 时贴缓存位图，没有可拖动的画布", async () => {
    await mount(figure({}));
    expect(view?.container.querySelector("[data-art]")?.getAttribute("data-art")).toBe("skin");
    expect(spinCanvas()).toBeNull();
  });

  it("人偶也能拖动转身：皮肤取不到时 interactive 的画布先贴人偶的默认姿态，拖动后按新姿态现画", async () => {
    view = render(<AccountFigure uuid="u2" skin={null} scale={6} interactive />);
    await settle();
    expect(view.container.querySelector("[data-art]")?.getAttribute("data-art")).toBe("mannequin");
    expect(onDisplay().at(-1)?.source).toBe(mannequinFigure("u2", "wide", 6));
    painted.length = 0;
    dragBy(60);
    expect(painted).toEqual([REST_POSE.yaw + Math.PI / 3]);
  });

  it("皮肤到了以后垫在下面的人偶不再接拖动：可拖动的画布只剩皮肤那一张", async () => {
    view = render(figure());
    expect(view.container.querySelectorAll('canvas[data-tauri-drag-region="false"]')).toHaveLength(1);
    expect(onDisplay().at(-1)?.source).toBe(mannequinFigure("u1", "wide", 6));
    await settle();
    expect(view.container.querySelectorAll('canvas[data-tauri-drag-region="false"]')).toHaveLength(1);
    expect(cachedDrawn()).toHaveLength(1);
  });

  it("不进键盘焦点序列，也不是窗口拖动区；label 时根元素仍是 role=img", async () => {
    await mount(figure({ interactive: true, label: "Steve 的立绘" }));
    const element = requireCanvas();
    expect(element.hasAttribute("tabindex")).toBe(false);
    expect(element.getAttribute("aria-hidden")).toBe("true");
    const root = view?.container.firstElementChild;
    expect(root?.getAttribute("role")).toBe("img");
    expect(root?.getAttribute("aria-label")).toBe("Steve 的立绘");
  });

  it("静止时不跑循环：挂载后只贴一次缓存位图，帧队列是空的", async () => {
    await mount();
    expect(frames.size).toBe(0);
    expect(cachedDrawn()).toHaveLength(1);
    expect(onDisplay()).toHaveLength(1);
  });

  it("拖动时只在姿态变化后申请一帧，画完不再排下一帧", async () => {
    await mount();
    pointer("pointerdown", 100);
    expect(frames.size).toBe(0);
    pointer("pointermove", 160);
    pointer("pointermove", 170);
    expect(frames.size).toBe(1);
    const before = onDisplay().length;
    runFrame();
    expect(frames.size).toBe(0);
    // 转动中的姿态现画，不走默认姿态的缓存
    expect(onDisplay().length).toBeGreaterThan(before);
    expect(cachedDrawn()).toHaveLength(1);
  });

  it("移动不到判定距离不算拖动，也不重画", async () => {
    await mount();
    pointer("pointerdown", 100);
    pointer("pointermove", 103);
    expect(frames.size).toBe(0);
    pointer("pointerup", 103);
    expect(frames.size).toBe(0);
    expect(onDisplay()).toHaveLength(1);
  });

  it("松手后缓动回默认姿态：逐帧重画，到位后贴回缓存位图并停下", async () => {
    await mount();
    dragBy(60);
    pointer("pointerup", 160);
    expect(frames.size).toBe(1);
    let steps = 0;
    while (frames.size > 0) {
      runFrame();
      expect(++steps).toBeLessThan(120);
    }
    // 不是一帧跳回去：中间确实走了好几帧
    expect(steps).toBeGreaterThan(5);
    expect(cachedDrawn()).toHaveLength(2);
    expect(onDisplay()[onDisplay().length - 1].source).toBe(skinFigureCanvas(loaded(), 6, 1));
  });

  it("松手接着手上的角速度：甩动中松手先顺着甩的方向多转一段，停住再松手第一帧就往回走", async () => {
    await mount();
    /** 30 ms 一步向右拖 60 px（转 60 度），releaseAt 时松手，返回松手后第一帧画的 yaw。 */
    const flick = (releaseAt: number) => {
      pointer("pointerdown", 100, {}, 1000);
      pointer("pointermove", 130, {}, 1032);
      pointer("pointermove", 160, {}, 1064);
      runFrame();
      painted.length = 0;
      pointer("pointerup", 160, {}, releaseAt);
      runFrame();
      const [first] = painted;
      while (frames.size > 0) runFrame();
      return first;
    };
    const released = REST_POSE.yaw + Math.PI / 3;
    expect(flick(1070)).toBeGreaterThan(released);
    expect(flick(1300)).toBeLessThan(released);
  });

  it("减少动画：松手直接回位，不排帧", async () => {
    await mount(<MotionConfig reducedMotion="always">{figure()}</MotionConfig>);
    dragBy(60);
    const before = cachedDrawn().length;
    pointer("pointerup", 160);
    expect(frames.size).toBe(0);
    expect(cachedDrawn()).toHaveLength(before + 1);
  });

  it("回位途中按住又原地松手：继续回位，不会停在半路", async () => {
    await mount();
    dragBy(60);
    pointer("pointerup", 160);
    runFrame();
    runFrame();
    pointer("pointerdown", 300);
    runFrame();
    expect(frames.size).toBe(0);
    pointer("pointerup", 300);
    expect(frames.size).toBe(1);
    while (frames.size > 0) runFrame();
    expect(onDisplay()[onDisplay().length - 1].source).toBe(skinFigureCanvas(loaded(), 6, 1));
  });

  it("指针被系统收走时按松手处理", async () => {
    await mount();
    dragBy(60);
    pointer("pointercancel", 160);
    expect(frames.size).toBe(1);
  });

  it("只响应主键，别的指针的移动不算", async () => {
    await mount();
    pointer("pointerdown", 100, { button: 2 });
    pointer("pointermove", 200);
    expect(frames.size).toBe(0);
    pointer("pointerdown", 100);
    pointer("pointermove", 200, { pointerId: 2 });
    expect(frames.size).toBe(0);
  });

  it("捕获指针：拖出画布范围照样跟手", async () => {
    await mount();
    pointer("pointerdown", 100);
    expect(HTMLCanvasElement.prototype.setPointerCapture).toHaveBeenCalledWith(1);
  });

  describe("父组件重渲染（问候卡随下载进度刷新）", () => {
    it("拖动不被打断：不回默认姿态，后续移动继续跟手", async () => {
      await mount();
      dragBy(60);
      const restDraws = cachedDrawn().length;
      view?.rerender(figure());
      expect(cachedDrawn()).toHaveLength(restDraws);
      pointer("pointermove", 200);
      expect(frames.size).toBe(1);
      runFrame();
      expect(cachedDrawn()).toHaveLength(restDraws);
    });

    it("回位不被打断：逐帧缓动到位，不一下跳回去", async () => {
      await mount();
      dragBy(60);
      pointer("pointerup", 160);
      runFrame();
      const restDraws = cachedDrawn().length;
      view?.rerender(figure());
      expect(cachedDrawn()).toHaveLength(restDraws);
      expect(frames.size).toBe(1);
      while (frames.size > 0) runFrame();
      expect(cachedDrawn()).toHaveLength(restDraws + 1);
    });

    it("皮肤真的换了才重置：换一张皮肤回到默认姿态", async () => {
      await mount();
      dragBy(60);
      view?.rerender(<AccountFigure uuid="u1" skin={{ ...REMOTE, model: "slim" }} scale={6} interactive />);
      expect(onDisplay()[onDisplay().length - 1].source).toBe(skinFigureCanvas({ ...loaded(), model: "slim" }, 6, 1));
      pointer("pointermove", 200);
      expect(frames.size).toBe(0);
    });
  });

  it("卸载时取消排着的帧", async () => {
    await mount();
    dragBy(60);
    pointer("pointerup", 160);
    expect(frames.size).toBe(1);
    view?.unmount();
    view = undefined;
    expect(frames.size).toBe(0);
  });

  describe("放在按钮里（主页的立绘是「管理账户」按钮）", () => {
    let onClick: Mock<() => void>;

    const inButton = async () => {
      onClick = vi.fn<() => void>();
      await mount(
        <button type="button" onClick={onClick}>
          {figure()}
        </button>,
      );
    };

    const click = () => act(() => requireCanvas().click());

    it("拖完松手产生的 click 不触发按钮", async () => {
      await inButton();
      dragBy(60);
      pointer("pointerup", 160);
      click();
      expect(onClick).not.toHaveBeenCalled();
    });

    it("手抖的短按仍是点按钮", async () => {
      await inButton();
      pointer("pointerdown", 100);
      pointer("pointermove", 102);
      pointer("pointerup", 102);
      click();
      expect(onClick).toHaveBeenCalledTimes(1);
    });

    it("只吞一次：拖完的下一次点按恢复正常", async () => {
      await inButton();
      dragBy(60);
      pointer("pointerup", 160);
      click();
      pointer("pointerdown", 100);
      pointer("pointerup", 100);
      click();
      expect(onClick).toHaveBeenCalledTimes(1);
    });

    it("拖完没有产生 click 时，吞 click 的标记不留到下一次", async () => {
      await inButton();
      dragBy(60);
      pointer("pointercancel", 160);
      pointer("pointerdown", 100);
      pointer("pointerup", 100);
      click();
      expect(onClick).toHaveBeenCalledTimes(1);
    });
  });
});

describe("披风", () => {
  const CAPE = "c3".repeat(20);
  const CAPED = { ...REMOTE, cape: { sha1: CAPE } } as const;
  const capeAddress = `http://petalfall-tex.localhost/cape/${CAPE}.png`;
  const capeRequested = () => fetchMock.mock.calls.some(([url]) => url.includes("/cape/"));

  /** 带上这次取到的披风位图的皮肤：成图按皮肤位图与披风键缓存，期望的那一张从同一份缓存取出。 */
  function caped(): LoadedSkin {
    if (capeBitmap === null) throw new Error("披风还没取到");
    return { ...loaded(), cape: { bitmap: capeBitmap as unknown as ImageBitmap, key: CAPE } };
  }

  it("立绘按皮肤信息里的 sha1 取 /cape/，默认姿态的成图带上披风", async () => {
    await mount(<AccountFigure uuid="u1" skin={CAPED} scale={6} interactive />);
    expect(fetchMock).toHaveBeenCalledWith(capeAddress, { mode: "cors" });
    expect(onDisplay().at(-1)?.source).toBe(skinFigureCanvas(caped(), 6, 1));
    expect(onDisplay().at(-1)?.source).not.toBe(skinFigureCanvas(loaded(), 6, 1));
  });

  it("头像不画披风，也不发 /cape/ 请求", async () => {
    await mount(<AccountAvatar uuid="u1" skin={CAPED} size={40} />);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(capeRequested()).toBe(false);
  });

  it("本机没有材质源、默认皮肤画不出来时是人偶：不画披风，也不取披风", async () => {
    await mount(<AccountFigure uuid="u3" skin={{ kind: "default", path: "entity/player/wide/steve", model: "wide", cape: { sha1: CAPE } }} scale={6} interactive />);
    expect(view?.container.querySelector("[data-art]")?.getAttribute("data-art")).toBe("mannequin");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("披风取不到：皮肤照画，不画披风", async () => {
    fetchMock.mockImplementation(async (url: string) => (url.includes("/cape/") ? { ok: false, status: 404, blob: async () => new Blob() } : { ok: true, status: 200, blob: async () => new Blob([url]) }));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount(<AccountFigure uuid="u1" skin={CAPED} scale={6} interactive />);
    expect(view?.container.querySelector("[data-art]")?.getAttribute("data-art")).toBe("skin");
    expect(onDisplay().at(-1)?.source).toBe(skinFigureCanvas(loaded(), 6, 1));
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });

  it("披风不是 64 × 32（高清披风、22 × 17 旧披风）：不画披风，同一地址只记一次 warn", async () => {
    capeSize = { width: 128, height: 64 };
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await mount(
      <>
        <AccountFigure uuid="u1" skin={CAPED} scale={6} interactive />
        <AccountFigure uuid="u1" skin={CAPED} scale={5} />
      </>,
    );
    view?.rerender(
      <>
        <AccountFigure uuid="u1" skin={CAPED} scale={6} interactive />
        <AccountFigure uuid="u1" skin={CAPED} scale={4} />
      </>,
    );
    await settle();
    expect(onDisplay().at(-1)?.source).toBe(skinFigureCanvas(loaded(), 6, 1));
    const capeWarnings = warn.mock.calls.filter(([message]) => String(message).includes("披风尺寸 128x64"));
    expect(capeWarnings).toHaveLength(1);
    expect(String(capeWarnings[0][0])).toContain(capeAddress);
    warn.mockRestore();
  });

  describe("useSkin：披风与皮肤一起换上", () => {
    const OLD = { kind: "remote", sha1: "a1".repeat(20), model: "wide", hat: true } as const;
    const NEW = { kind: "remote", sha1: "b2".repeat(20), model: "wide", hat: true, cape: { sha1: CAPE } } as const;
    let keys: (string | null)[];
    let capes: (string | null)[];
    let arrive: () => void;

    function Probe({ skin, withCape }: { skin: SkinSource; withCape: boolean }) {
      const shown = useSkin(skin, withCape);
      keys.push(shown === null ? null : shown.key);
      capes.push(shown === null || shown.skin.cape === null ? null : shown.skin.cape.key);
      return null;
    }

    /** 连续相同的去掉，只留每次换图。 */
    const changes = (list: (string | null)[]) => list.filter((key, i) => i === 0 || key !== list[i - 1]);

    beforeEach(() => {
      keys = [];
      capes = [];
      const gate = new Promise<void>((resolve) => {
        arrive = resolve;
      });
      fetchMock.mockImplementation(async (url: string) => {
        if (url.includes("/cape/")) await gate;
        return { ok: true, status: 200, blob: async () => new Blob([url]) };
      });
    });

    it("新皮肤先到、披风还没落定：仍是上一张；披风到了皮肤与披风一次换上，中间没有不带披风的新皮肤", async () => {
      await mount(<Probe skin={OLD} withCape />);
      expect(keys.at(-1)).toBe(OLD.sha1);
      view?.rerender(<Probe skin={NEW} withCape />);
      await settle();
      expect(fetchMock.mock.calls.map(([url]) => url)).toContain(`http://petalfall-tex.localhost/skin/${NEW.sha1}.png`);
      expect(keys.at(-1)).toBe(OLD.sha1);
      arrive();
      await settle();
      expect(keys.at(-1)).toBe(`${NEW.sha1}+cape:${CAPE}`);
      expect(changes(keys)).toEqual([null, OLD.sha1, `${NEW.sha1}+cape:${CAPE}`]);
      expect(capes.at(-1)).toBe(CAPE);
    });

    it("第一次挂载就带披风：披风到之前是人偶，之后皮肤与披风一起出现", async () => {
      await mount(<Probe skin={NEW} withCape />);
      expect(keys.at(-1)).toBeNull();
      arrive();
      await settle();
      expect(changes(keys)).toEqual([null, `${NEW.sha1}+cape:${CAPE}`]);
    });

    it("withCape 为假（头像）：不等披风，也不取披风", async () => {
      await mount(<Probe skin={NEW} withCape={false} />);
      expect(changes(keys)).toEqual([null, NEW.sha1]);
      expect(capes.every((cape) => cape === null)).toBe(true);
      expect(capeRequested()).toBe(false);
    });
  });
});
