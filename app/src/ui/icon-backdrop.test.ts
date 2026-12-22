// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  analyzeIconPixels,
  clearIconPaletteCache,
  drawIconBackdrop,
  extractIconPalette,
  fallbackIconPalette,
  hueDistance,
} from "./icon-backdrop";

interface RecordedGradient {
  kind: "linear" | "radial";
  coords: number[];
  stops: { offset: number; color: string }[];
}

interface RecordedDraw {
  source: unknown;
  args: number[];
  smoothing: boolean;
  alpha: number;
  composite: string;
}

interface FullCanvasSpy {
  ctx: CanvasRenderingContext2D;
  gradients: RecordedGradient[];
  fills: { style: unknown; rect: [number, number, number, number] }[];
  draws: RecordedDraw[];
  buffers: FullCanvasSpy[];
  sampleReads: { count: number };
}

function makeFullContext(pixelProvider?: () => Uint8ClampedArray, sharedBuffers: FullCanvasSpy[] = [], sampleReads = { count: 0 }): FullCanvasSpy {
  const gradients: RecordedGradient[] = [];
  const fills: { style: unknown; rect: [number, number, number, number] }[] = [];
  const draws: RecordedDraw[] = [];
  const stateStack: { globalAlpha: number; globalCompositeOperation: string; imageSmoothingEnabled: boolean }[] = [];

  const ctx = {
    globalAlpha: 1,
    globalCompositeOperation: "source-over",
    imageSmoothingEnabled: true,
    imageSmoothingQuality: "low",
    fillStyle: "" as unknown,
    clearRect: vi.fn(),
    save() {
      stateStack.push({
        globalAlpha: this.globalAlpha,
        globalCompositeOperation: this.globalCompositeOperation,
        imageSmoothingEnabled: this.imageSmoothingEnabled,
      });
    },
    restore() {
      const prev = stateStack.pop();
      if (!prev) return;
      this.globalAlpha = prev.globalAlpha;
      this.globalCompositeOperation = prev.globalCompositeOperation;
      this.imageSmoothingEnabled = prev.imageSmoothingEnabled;
    },
    createLinearGradient(...coords: number[]) {
      const g: RecordedGradient = { kind: "linear", coords, stops: [] };
      gradients.push(g);
      return {
        addColorStop(offset: number, color: string) {
          g.stops.push({ offset, color });
        },
      };
    },
    createRadialGradient(...coords: number[]) {
      const g: RecordedGradient = { kind: "radial", coords, stops: [] };
      gradients.push(g);
      return {
        addColorStop(offset: number, color: string) {
          g.stops.push({ offset, color });
        },
      };
    },
    fillRect(x: number, y: number, w: number, h: number) {
      fills.push({ style: this.fillStyle, rect: [x, y, w, h] });
    },
    drawImage(source: unknown, ...args: number[]) {
      draws.push({
        source,
        args,
        smoothing: this.imageSmoothingEnabled,
        alpha: this.globalAlpha,
        composite: this.globalCompositeOperation,
      });
    },
    getImageData(_x: number, _y: number, w: number, h: number) {
      sampleReads.count += 1;
      const data = pixelProvider ? pixelProvider() : new Uint8ClampedArray(w * h * 4);
      return { width: w, height: h, data };
    },
  };

  return {
    ctx: ctx as unknown as CanvasRenderingContext2D,
    gradients,
    fills,
    draws,
    buffers: sharedBuffers,
    sampleReads,
  };
}

function stubFullOffscreen(pixelProvider?: () => Uint8ClampedArray) {
  const buffers: FullCanvasSpy[] = [];
  const sampleReads = { count: 0 };
  class SpyOffscreenCanvas {
    private spy: FullCanvasSpy;
    constructor(
      public width: number,
      public height: number,
    ) {
      this.spy = makeFullContext(pixelProvider, buffers, sampleReads);
      buffers.push(this.spy);
    }
    getContext() {
      return this.spy.ctx;
    }
  }
  vi.stubGlobal("OffscreenCanvas", SpyOffscreenCanvas);
  return { buffers, sampleReads };
}

/** 构造 16×16 RGBA 像素数组：回调按像素序号给出 [r, g, b, a]。 */
function buildPixels(pixelAt: (index: number) => [number, number, number, number]): Uint8ClampedArray {
  const out = new Uint8ClampedArray(16 * 16 * 4);
  for (let i = 0; i < 256; i++) {
    const [r, g, b, a] = pixelAt(i);
    out[i * 4] = r;
    out[i * 4 + 1] = g;
    out[i * 4 + 2] = b;
    out[i * 4 + 3] = a;
  }
  return out;
}

/** 解析 hsl(H S% L%) 或 hsl(H S% L% / A) 里的色相、饱和度与明度。 */
function parseHslStop(color: string): { h: number; s: number; l: number; a: number } {
  const m = /^hsl\((\d+)\s+(\d+)%\s+(\d+)%(?:\s*\/\s*([\d.]+))?\)$/.exec(color);
  if (!m) throw new Error(`无法解析 HSL 色停：${color}`);
  return {
    h: Number(m[1]),
    s: Number(m[2]),
    l: Number(m[3]),
    a: m[4] === undefined ? 1 : Number(m[4]),
  };
}

afterEach(() => {
  clearIconPaletteCache();
  vi.unstubAllGlobals();
});

describe("extractIconPalette 与 analyzeIconPixels", () => {
  it("从双色图标中提取主色相与差异明显的副色相，跳过 alpha < 48 的透明像素", () => {
    // 40% 透明底、38% 暖铜橙（约 28°）、22% 青蓝（约 200°）
    const pixels = buildPixels((i) => {
      if (i < 100) return [255, 0, 255, 12];
      if (i < 198) return [230, 120, 30, 255];
      return [35, 145, 215, 255];
    });
    const palette = analyzeIconPixels(pixels, 340);
    expect(palette.grayscale).toBe(false);
    expect(hueDistance(palette.primary.h, 28)).toBeLessThan(12);
    expect(hueDistance(palette.secondary.h, 200)).toBeLessThan(12);
    expect(hueDistance(palette.primary.h, palette.secondary.h)).toBeGreaterThan(140);
  });

  it("单色系彩色图标：主色取实际色相，副色顺延 28° 形成柔和层次", () => {
    const pixels = buildPixels(() => [46, 196, 98, 255]);
    const palette = analyzeIconPixels(pixels, 10);
    expect(palette.grayscale).toBe(false);
    expect(hueDistance(palette.primary.h, 141)).toBeLessThan(10);
    expect(hueDistance(palette.secondary.h, (palette.primary.h + 28) % 360)).toBeLessThan(1);
  });

  it("全为灰阶像素时标记 grayscale 并压低饱和度，保留灰调肌理", () => {
    const pixels = buildPixels((i) => (i % 2 === 0 ? [72, 72, 72, 255] : [210, 210, 210, 255]));
    const palette = analyzeIconPixels(pixels, 215);
    expect(palette.grayscale).toBe(true);
    expect(palette.primary.s).toBeLessThanOrEqual(12);
    expect(palette.secondary.s).toBeLessThanOrEqual(12);
  });

  it("全透明（alpha < 48）或无 2D 上下文时优雅回退到 [fallbackHue, (fallbackHue + 28) % 360]", () => {
    const transparent = buildPixels(() => [120, 200, 80, 32]);
    expect(analyzeIconPixels(transparent, 350)).toEqual(fallbackIconPalette(350));
    expect(fallbackIconPalette(350).primary.h).toBe(350);
    expect(fallbackIconPalette(350).secondary.h).toBe(18);

    vi.stubGlobal("OffscreenCanvas", undefined);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    const bitmap = { width: 64, height: 64 } as ImageBitmap;
    expect(extractIconPalette(bitmap, 125)).toEqual(fallbackIconPalette(125));
  });

  it("按 url 缓存提取结果：同一地址重复绘制不重复采样 getImageData", () => {
    const pixels = buildPixels(() => [220, 80, 140, 255]);
    const { sampleReads } = stubFullOffscreen(() => pixels);
    const bitmap = { width: 64, height: 64 } as ImageBitmap;

    const first = extractIconPalette(bitmap, 40, "https://cdn.modrinth.com/data/a/icon.png");
    const second = extractIconPalette(bitmap, 40, "https://cdn.modrinth.com/data/a/icon.png");
    expect(first).toEqual(second);
    expect(sampleReads.count).toBe(1);

    extractIconPalette(bitmap, 40, "https://cdn.modrinth.com/data/b/icon.png");
    expect(sampleReads.count).toBe(2);
  });
});

describe("drawIconBackdrop", () => {
  it("日樱与夜樱明度钳制：日樱色停落在 [89%, 97%]，夜樱色停落在 [17%, 26%]，铺斜向底色加两团偏心径向柔光", () => {
    const pixels = buildPixels((i) => (i < 160 ? [220, 70, 130, 255] : [70, 165, 230, 255]));
    stubFullOffscreen(() => pixels);
    const bitmap = { width: 64, height: 64 } as ImageBitmap;

    const dayTarget = makeFullContext();
    drawIconBackdrop(dayTarget.ctx, 280, 78, 1, bitmap, 340, false, { cacheKey: "https://cdn.modrinth.com/data/p/icon.png", naturalWidth: 64 });
    expect(dayTarget.gradients.map((g) => g.kind)).toEqual(["linear", "radial", "radial"]);
    for (const g of dayTarget.gradients) {
      for (const stop of g.stops) {
        const { l } = parseHslStop(stop.color);
        expect(l).toBeGreaterThanOrEqual(89);
        expect(l).toBeLessThanOrEqual(97);
      }
    }

    const nightTarget = makeFullContext();
    drawIconBackdrop(nightTarget.ctx, 280, 78, 1, bitmap, 340, true, { cacheKey: "https://cdn.modrinth.com/data/p/icon.png", naturalWidth: 64 });
    expect(nightTarget.gradients.map((g) => g.kind)).toEqual(["linear", "radial", "radial"]);
    for (const g of nightTarget.gradients) {
      for (const stop of g.stops) {
        const { l } = parseHslStop(stop.color);
        expect(l).toBeGreaterThanOrEqual(17);
        expect(l).toBeLessThanOrEqual(26);
      }
    }
  });

  it("右侧局部放大轮廓：避开左侧 64px 图标区、中心落在 62%–82%、高度 1.35–1.6 倍；小像素图关平滑、高清图开平滑，经 destination-in 水平渐隐叠绘", () => {
    const pixels = buildPixels(() => [90, 175, 110, 255]);
    const { buffers } = stubFullOffscreen(() => pixels);

    // 1. 32×32 像素风图标（日樱 alpha = 0.13，imageSmoothingEnabled = false）
    const pixelIcon = { width: 32, height: 32 } as ImageBitmap;
    const daySpy = makeFullContext();
    drawIconBackdrop(daySpy.ctx, 280, 78, 1, pixelIcon, 120, false, { naturalWidth: 32 });

    // 最后一个离屏缓冲用于轮廓肌理 + destination-in 水平渐隐遮罩
    const silhouetteBuf = buffers.at(-1);
    if (!silhouetteBuf) throw new Error("未创建轮廓离屏缓冲");
    expect(silhouetteBuf.draws).toHaveLength(1);
    const bufDraw = silhouetteBuf.draws[0];
    expect(bufDraw.smoothing).toBe(false);
    const [, , , , dx, dy, drawW, drawH] = bufDraw.args;
    const cx = dx + drawW / 2;
    expect(dx).toBeGreaterThan(78);
    expect(cx / 280).toBeGreaterThanOrEqual(0.62);
    expect(cx / 280).toBeLessThanOrEqual(0.82);
    expect(drawH / 78).toBeGreaterThanOrEqual(1.35);
    expect(drawH / 78).toBeLessThanOrEqual(1.6);
    expect(dy).toBeLessThan(0);
    expect(dy + drawH).toBeGreaterThan(78);
    // 水平渐隐遮罩走 destination-in，左缘从 0 起渐显
    expect(silhouetteBuf.gradients).toHaveLength(1);
    expect(parseHslStop(silhouetteBuf.gradients[0].stops[0].color).a).toBe(0);

    // 合成到目标画布：日樱不透明度 0.13
    expect(daySpy.draws).toHaveLength(1);
    expect(daySpy.draws[0].alpha).toBeCloseTo(0.13, 3);
    expect(daySpy.draws[0].smoothing).toBe(false);

    // 2. 256×256 高清图标（夜樱 alpha = 0.17，imageSmoothingEnabled = true）
    const hdIcon = { width: 128, height: 128 } as ImageBitmap;
    const nightSpy = makeFullContext();
    drawIconBackdrop(nightSpy.ctx, 280, 78, 1, hdIcon, 120, true, { naturalWidth: 256 });
    const hdBuf = buffers.at(-1);
    expect(hdBuf?.draws[0].smoothing).toBe(true);
    expect(nightSpy.draws[0].alpha).toBeCloseTo(0.17, 3);
    expect(nightSpy.draws[0].smoothing).toBe(true);
  });
});
