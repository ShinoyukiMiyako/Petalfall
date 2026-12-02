// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { clearArtCache } from "../../mc/useArt";
import { render, stubMatchMedia, type Rendered } from "../../test/dom";
import { stubCanvas, type CanvasStub } from "../illustrations/test-canvas";
import { CapeSwatch } from "./CapeSwatch";

const CAPE = "ab".repeat(20);
const DRAFT = "cd".repeat(20);

let view: Rendered | undefined;
let canvas: CanvasStub;
let fetchMock: ReturnType<typeof vi.fn>;
let size = { width: 64, height: 32 };
let warn: MockInstance<typeof console.warn>;
const bitmaps: { width: number; height: number; url: string }[] = [];

beforeEach(() => {
  stubMatchMedia(false);
  canvas = stubCanvas();
  vi.stubGlobal("navigator", { userAgent: "Windows" });
  fetchMock = vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) }));
  vi.stubGlobal("fetch", fetchMock);
  vi.stubGlobal(
    "createImageBitmap",
    vi.fn(async (blob: Blob) => {
      const bitmap = { ...size, url: await blob.text() };
      bitmaps.push(bitmap);
      return bitmap;
    }),
  );
  warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  size = { width: 64, height: 32 };
  bitmaps.length = 0;
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  clearArtCache();
  vi.unstubAllGlobals();
});

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
const root = () => view?.container.firstElementChild as HTMLElement;

describe("CapeSwatch", () => {
  it("远程披风按缓存键经 /cape/ 取，裁出外侧正面 (1, 1, 10, 16)，scale 3 按 dpr 1 放大成 30 × 48", async () => {
    view = render(<CapeSwatch source={{ kind: "cape", sha1: CAPE }} scale={3} />);
    expect(root().dataset.art).toBe("placeholder");
    await settle();
    expect(fetchMock).toHaveBeenCalledWith(`http://petalfall-tex.localhost/cape/${CAPE}.png`, { mode: "cors" });
    expect(root().dataset.art).toBe("cape");
    expect([root().style.width, root().style.height]).toEqual(["30px", "48px"]);
    expect(canvas.sourceRects(bitmaps[0])).toEqual(["1,1,10,16"]);
    expect(canvas.draws.find((d) => d.source === bitmaps[0])?.canvas).toMatchObject({ width: 30, height: 48 });
    expect(root().getAttribute("aria-hidden")).toBe("true");
  });

  it("草稿按草稿键经 /draft/ 取；scale 4 为 40 × 64；带名称时是一张有名字的图", async () => {
    view = render(<CapeSwatch source={{ kind: "draft", key: DRAFT }} scale={4} label="新披风" />);
    await settle();
    expect(fetchMock).toHaveBeenCalledWith(`http://petalfall-tex.localhost/draft/${DRAFT}.png`, { mode: "cors" });
    expect(root().dataset.art).toBe("cape");
    expect(canvas.draws.find((d) => d.source === bitmaps[0])?.canvas).toMatchObject({ width: 40, height: 64 });
    expect(root().getAttribute("role")).toBe("img");
    expect(root().getAttribute("aria-label")).toBe("新披风");
  });

  it.each([
    [64, 64],
    [128, 64],
    [22, 17],
  ])("不是 64 × 32（%i × %i）：画占位块、不裁图，同一地址只记一次 warn", async (width, height) => {
    size = { width, height };
    const sha1 = `${width}`.padStart(2, "0").slice(0, 2).repeat(20);
    view = render(<CapeSwatch source={{ kind: "cape", sha1 }} scale={3} />);
    await settle();
    expect(root().dataset.art).toBe("placeholder");
    expect(canvas.sourceRects(bitmaps[0])).toEqual([]);
    view.rerender(<CapeSwatch source={{ kind: "cape", sha1 }} scale={4} />);
    await settle();
    expect(warn.mock.calls.filter((c) => String(c[0]).includes(`${width}x${height}`))).toHaveLength(1);
  });

  it("取不到（404）：一直是占位块", async () => {
    fetchMock.mockImplementation(async () => ({ ok: false, status: 404, blob: async () => new Blob() }));
    view = render(<CapeSwatch source={{ kind: "cape", sha1: "ef".repeat(20) }} scale={3} />);
    await settle();
    expect(root().dataset.art).toBe("placeholder");
    expect(bitmaps).toEqual([]);
  });

  it("同一件披风在几处出现只裁一次", async () => {
    view = render(
      <>
        <CapeSwatch source={{ kind: "cape", sha1: CAPE }} scale={3} />
        <CapeSwatch source={{ kind: "cape", sha1: CAPE }} scale={3} />
      </>,
    );
    await settle();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(canvas.sourceRects(bitmaps[0])).toEqual(["1,1,10,16"]);
  });
});
