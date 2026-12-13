// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, type CanvasStub } from "../../art/illustrations/test-canvas";
import { render, stubMatchMedia, type Rendered } from "../../test/dom";
import { RemoteImageProvider } from "../../ui/remote-image";
import { ShotFull } from "./ShotImage";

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
