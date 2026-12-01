// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, stubMatchMedia, type MediaQueryStub, type Rendered } from "../../test/dom";
import data from "../blossom-branch.json";
import { BloomStage, bloomSize, type BloomLevel, type BloomMode } from "./BloomStage";
import { stubCanvas, type CanvasStub } from "./test-canvas";

type SpriteName = keyof typeof data.sprites;
type PaletteKey = keyof typeof data.palette;

/** 每档该取的精灵与它的格数，写成字面表：档与精灵对错了，从同一份映射推出的期望值发现不了。 */
const LEVELS: readonly (readonly [BloomLevel, SpriteName, number, number])[] = [
  [1, "sprigStage1", 9, 10],
  [2, "sprigStage2", 9, 10],
  [3, "sprigStage3", 9, 10],
  [4, "sprigStage4", 9, 10],
];

/** 花枝调色板里的木色键；其余键是花、花苞与花瓣。 */
const WOOD_KEYS = new Set(["w", "d", "m", "l", "h"]);

/**
 * 四档精灵用到的木色，两种明暗各一套，写成字面值：日樱是花枝调色板的原值，夜樱是提亮后的值。
 * 夜樱错拿了日樱那一套、或者换色时连花一起换了，按这张表算出的期望值都对不上。
 */
const WOOD: Readonly<Record<BloomMode, Readonly<Record<string, string>>>> = {
  day: { d: "#6A3650", m: "#874A68" },
  night: { d: "#964C71", m: "#AC6789" },
};

const rgbaOf = (hex: string) => [1, 3, 5].map((i) => Number.parseInt(hex.slice(i, i + 2), 16)).concat(255);

/** 一格该画的颜色：木色查上面的字面表，花与花苞两种明暗都取素材调色板。 */
function hexOf(ch: string, mode: BloomMode): string {
  if (!WOOD_KEYS.has(ch)) return data.palette[ch as PaletteKey];
  const hex = WOOD[mode][ch];
  if (hex === undefined) throw new Error(`字面表里没有${mode === "day" ? "日樱" : "夜樱"}木色 ${ch}`);
  return hex;
}

/** 直接从素材 JSON 逐格放大：不经产品代码的解析与调色板换算，色调换错、精灵取错、明暗取错都对不上。 */
function expectedRaster(sprite: SpriteName, cellDevice: number, mode: BloomMode): number[] {
  const rows = data.sprites[sprite];
  const width = rows[0].length * cellDevice;
  const out = new Array<number>(width * rows.length * cellDevice * 4).fill(0);
  rows.forEach((row, gy) =>
    [...row].forEach((ch, gx) => {
      if (ch === ".") return;
      const rgba = rgbaOf(hexOf(ch, mode));
      for (let dy = 0; dy < cellDevice; dy++) {
        for (let dx = 0; dx < cellDevice; dx++) out.splice(((gy * cellDevice + dy) * width + gx * cellDevice + dx) * 4, 4, ...rgba);
      }
    }),
  );
  return out;
}

// jsdom 环境里的 URL 是 jsdom 自己的实现，node:fs 不认，按文件路径读
const CSS = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "BloomStage.module.css"), "utf8").replace(/\r\n/g, "\n").replace(/\/\*[\s\S]*?\*\//g, "");

/** 位图里写像素的调用：每栅格化一次写一次。 */
const puts = (source: unknown) => (source as OffscreenCanvas).getContext("2d")?.putImageData as unknown as { mock: { calls: [ImageData, number, number][] } };

describe("bloomSize", () => {
  it.each(LEVELS)("第 %d 档（%s）：盒子是 %d x %d 格乘格宽", (level, sprite, cols, rows) => {
    expect([data.sprites[sprite][0].length, data.sprites[sprite].length]).toEqual([cols, rows]);
    expect(bloomSize(level)).toEqual({ width: cols * 2, height: rows * 2 });
    for (let round = 0; round < 20; round++) {
      const cell = 0.5 + Math.random() * 6;
      expect(bloomSize(level, cell), `格宽 ${cell}`).toEqual({ width: cols * cell, height: rows * cell });
    }
  });

  it("默认格宽 2 下四档的盒子一样大，都是 18 x 20；格宽 3 下都是 27 x 30", () => {
    expect(LEVELS.map(([level]) => bloomSize(level))).toEqual(Array.from({ length: 4 }, () => ({ width: 18, height: 20 })));
    expect(LEVELS.map(([level]) => bloomSize(level, 2))).toEqual(Array.from({ length: 4 }, () => ({ width: 18, height: 20 })));
    expect(LEVELS.map(([level]) => bloomSize(level, 3))).toEqual(Array.from({ length: 4 }, () => ({ width: 27, height: 30 })));
  });

  it.each([0, 5, 2.5, -1, Number.NaN, "2", "toString"])("档 %o 不在 1 到 4 之间：抛错，不退回别的档", (level) => {
    expect(() => bloomSize(level as unknown as BloomLevel)).toThrow(`花期图形只有 1 到 4 档，收到 ${String(level)}`);
  });

  it.each([0, -2, Number.NaN, Number.POSITIVE_INFINITY])("格宽 %s 不是有限正数时抛错", (cell) => {
    expect(() => bloomSize(2, cell)).toThrow(`花期图形的格宽必须为有限正数：${cell}`);
  });
});

describe("四档精灵", () => {
  it("用到的调色板键是 C、L、M、S、d、m，每个都在调色板里有 #RRGGBB 色值，花心 C 是 #C73B7E", () => {
    const used = new Set(LEVELS.flatMap(([, sprite]) => data.sprites[sprite].flatMap((row) => [...row].filter((ch) => ch !== "."))));
    expect([...used].sort()).toEqual(["C", "L", "M", "S", "d", "m"]);
    for (const key of used) expect(data.palette[key as PaletteKey], key).toMatch(/^#[0-9A-F]{6}$/);
    expect(data.palette.C).toBe("#C73B7E");
  });

  it("夜樱只换枝的木色：sprigNight 的键正是四档精灵用到的木色 d、m，日樱原值与夜樱新值都与字面表相同", () => {
    const used = new Set(LEVELS.flatMap(([, sprite]) => data.sprites[sprite].flatMap((row) => [...row].filter((ch) => WOOD_KEYS.has(ch)))));
    expect([...used].sort()).toEqual(["d", "m"]);
    expect(Object.keys(data.sprigNight).sort()).toEqual([...used].sort());
    expect(data.sprigNight).toEqual(WOOD.night);
    expect({ d: data.palette.d, m: data.palette.m }).toEqual(WOOD.day);
    for (const key of used) expect(WOOD.night[key], key).not.toBe(WOOD.day[key]);
  });
});

describe("BloomStage", () => {
  let view: Rendered | undefined;
  let canvases: CanvasStub;
  let media: MediaQueryStub;

  beforeEach(() => {
    media = stubMatchMedia(false);
    canvases = stubCanvas();
  });

  afterEach(() => {
    view?.unmount();
    view = undefined;
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  function show(ui: ReactNode, dpr: number) {
    vi.stubGlobal("devicePixelRatio", dpr);
    view = render(ui);
    return [...view.container.querySelectorAll<HTMLElement>("[data-level]")].map((stage) => {
      const canvas = stage.querySelector("canvas");
      if (canvas === null) throw new Error("BloomStage 没有渲染 <canvas>");
      return { stage, canvas };
    });
  }

  /** 贴到这张画布上的最后一张位图。 */
  function sourceOf(canvas: HTMLCanvasElement): OffscreenCanvas {
    const draw = canvases.draws.filter((d) => d.canvas === canvas).at(-1);
    if (draw === undefined) throw new Error("画布上没有贴过位图");
    return draw.source as OffscreenCanvas;
  }

  /** 这张位图栅格化时写进去的像素；位图按明暗、档与每格设备像素缓存，只写一次。 */
  function pixelsOf(source: OffscreenCanvas): number[] {
    expect(puts(source).mock.calls).toHaveLength(1);
    return [...puts(source).mock.calls[0][0].data];
  }

  it.each(LEVELS)("日樱第 %d 档画的是精灵 %s，base 色调、花枝调色板的原木色，%d x %d 格每格整块放大", (level, sprite, cols, rows) => {
    const [{ stage, canvas }] = show(<BloomStage level={level} mode="day" />, 1);
    expect(stage.dataset.level).toBe(String(level));
    expect(stage.dataset.mode).toBe("day");
    expect([canvas.width, canvas.height]).toEqual([cols * 2, rows * 2]);
    const source = sourceOf(canvas);
    expect([source.width, source.height]).toEqual([cols * 2, rows * 2]);
    expect(pixelsOf(source)).toEqual(expectedRaster(sprite, 2, "day"));
  });

  it.each(LEVELS)("夜樱第 %d 档同样画精灵 %s，枝换成夜樱木色，%d x %d 格每格整块放大", (level, sprite, cols, rows) => {
    const [{ stage, canvas }] = show(<BloomStage level={level} mode="night" />, 1);
    expect(stage.dataset.mode).toBe("night");
    expect([canvas.width, canvas.height]).toEqual([cols * 2, rows * 2]);
    expect(pixelsOf(sourceOf(canvas))).toEqual(expectedRaster(sprite, 2, "night"));
  });

  // 每格设备像素 9 只有这里用：八张都是现画
  it("两种明暗逐格比对：木色的格子日樱是原木色、夜樱是夜樱木色，花与花苞的格子两边颜色相同", () => {
    const cell = 9;
    const shown = show(
      <>
        {LEVELS.flatMap(([level]) => [<BloomStage key={`day${level}`} level={level} mode="day" cell={cell} />, <BloomStage key={`night${level}`} level={level} mode="night" cell={cell} />])}
      </>,
      1,
    );
    expect(shown.map(({ stage }) => stage.dataset.mode)).toEqual(["day", "night", "day", "night", "day", "night", "day", "night"]);
    LEVELS.forEach(([level, sprite], i) => {
      const day = pixelsOf(sourceOf(shown[2 * i].canvas));
      const night = pixelsOf(sourceOf(shown[2 * i + 1].canvas));
      const rows = data.sprites[sprite];
      const width = rows[0].length * cell;
      let wood = 0;
      let flower = 0;
      rows.forEach((row, gy) =>
        [...row].forEach((ch, gx) => {
          if (ch === ".") return;
          const at = (gy * cell * width + gx * cell) * 4;
          const where = `第 ${level} 档 (${gx}, ${gy}) ${ch}`;
          if (WOOD_KEYS.has(ch)) {
            wood++;
            expect(day.slice(at, at + 4), where).toEqual(rgbaOf(WOOD.day[ch]));
            expect(night.slice(at, at + 4), where).toEqual(rgbaOf(WOOD.night[ch]));
          } else {
            flower++;
            expect(night.slice(at, at + 4), where).toEqual(day.slice(at, at + 4));
            expect(day.slice(at, at + 4), where).toEqual(rgbaOf(data.palette[ch as PaletteKey]));
          }
        }),
      );
      // 开的花越多、盖住的枝越多：两种格子各数一遍，比对确实覆盖到了两类格子
      expect([wood, flower], `第 ${level} 档`).toEqual([
        [10, 6],
        [8, 20],
        [6, 34],
        [4, 48],
      ][i]);
    });
  });

  // 每格设备像素 10 只有这里用：两张都是现画
  it("主题切换：同一张画布原地换贴夜樱的位图，切回日樱贴回原来那张，不再栅格化", () => {
    const [{ stage, canvas }] = show(<BloomStage level={1} mode="day" cell={10} />, 1);
    const day = sourceOf(canvas);
    expect(pixelsOf(day)).toEqual(expectedRaster("sprigStage1", 10, "day"));
    const drawn = canvases.draws.length;

    view?.rerender(<BloomStage level={1} mode="night" cell={10} />);
    const [after] = [...(view?.container.querySelectorAll<HTMLElement>("[data-level]") ?? [])];
    expect(after).toBe(stage);
    expect(stage.querySelector("canvas")).toBe(canvas);
    expect(stage.dataset.mode).toBe("night");
    expect(canvases.draws).toHaveLength(drawn + 1);
    const night = sourceOf(canvas);
    expect(night).not.toBe(day);
    expect(pixelsOf(night)).toEqual(expectedRaster("sprigStage1", 10, "night"));

    view?.rerender(<BloomStage level={1} mode="day" cell={10} />);
    expect(stage.dataset.mode).toBe("day");
    expect(canvases.draws).toHaveLength(drawn + 2);
    expect(sourceOf(canvas)).toBe(day);
    expect(puts(day).mock.calls).toHaveLength(1);
    expect(puts(night).mock.calls).toHaveLength(1);
  });

  // 每格设备像素 1 只有这里用：四张都是现画，位图的一个像素就是精灵的一格
  it("有颜色的格子一档比一档多：16、28、40、52", () => {
    const shown = show(
      <>
        {LEVELS.map(([level]) => (
          <BloomStage key={level} level={level} mode="day" cell={1} />
        ))}
      </>,
      1,
    );
    const counts = shown.map(({ canvas }) => {
      const source = sourceOf(canvas);
      expect([source.width, source.height]).toEqual([9, 10]);
      expect(puts(source).mock.calls).toHaveLength(1);
      const pixels = puts(source).mock.calls[0][0].data;
      let opaque = 0;
      for (let at = 3; at < pixels.length; at += 4) if (pixels[at] === 255) opaque++;
      return opaque;
    });
    expect(counts).toEqual([16, 28, 40, 52]);
  });

  // 缩放比、每格设备像素：不超过 2 × dpr 的最大整数
  it.each([
    [1, 2],
    [1.1, 2],
    [1.25, 2],
    [1.5, 3],
    [1.75, 3],
    [2, 4],
    [2.5, 5],
    [3, 6],
  ])("缩放比 %d：每格 %d 设备像素，外框等于 bloomSize，画布整设备像素居中、不出框", (dpr, cellDevice) => {
    const shown = show(
      <>
        {LEVELS.map(([level]) => (
          <BloomStage key={level} level={level} mode="day" />
        ))}
      </>,
      dpr,
    );
    expect(shown).toHaveLength(4);
    shown.forEach(({ stage, canvas }, i) => {
      const [level, , cols, rows] = LEVELS[i];
      const box = bloomSize(level);
      const where = `第 ${level} 档`;
      expect([stage.style.width, stage.style.height], where).toEqual([`${box.width}px`, `${box.height}px`]);
      expect([canvas.width, canvas.height], where).toEqual([cols * cellDevice, rows * cellDevice]);
      expect(Number.parseFloat(canvas.style.width) * dpr, where).toBeCloseTo(cols * cellDevice, 6);
      expect(Number.parseFloat(canvas.style.height) * dpr, where).toBeCloseTo(rows * cellDevice, 6);
      expect(sourceOf(canvas).width, where).toBe(cols * cellDevice);
      const axes = [
        [Number.parseFloat(stage.style.paddingLeft), box.width, cols],
        [Number.parseFloat(stage.style.paddingTop), box.height, rows],
      ] as const;
      for (const [inset, side, count] of axes) {
        const before = inset * dpr;
        const after = side * dpr - count * cellDevice - before;
        expect(before, where).toBeCloseTo(Math.round(before), 6);
        expect(after, where).toBeGreaterThanOrEqual(-1e-9);
        expect(after - before, where).toBeGreaterThanOrEqual(-1e-9);
        expect(after - before, where).toBeLessThan(2);
      }
    });
  });

  it("125% 下第 4 档：22.5 x 25 设备像素的框里画 18 x 20，左、上各让出整 2 个设备像素，余下的在右、下", () => {
    const [{ stage, canvas }] = show(<BloomStage level={4} mode="day" />, 1.25);
    expect([stage.style.width, stage.style.height]).toEqual(["18px", "20px"]);
    expect([stage.style.paddingLeft, stage.style.paddingTop]).toEqual(["1.6px", "1.6px"]);
    expect([canvas.width, canvas.height]).toEqual([18, 20]);
  });

  it("100% 下格子正好放满，没有内边距", () => {
    const [{ stage }] = show(<BloomStage level={1} mode="day" />, 1);
    expect([stage.style.paddingLeft, stage.style.paddingTop]).toEqual(["0px", "0px"]);
  });

  // 缓存是模块级的，跨用例留着：这里取别的用例没用过的每格设备像素 7、8，第一次都是现画
  it("同一档的几个实例共用一张位图，只栅格化一次；不同档各一张；缩放比不同而每格设备像素相同时也共用", () => {
    const shown = show(
      <>
        <BloomStage level={3} mode="day" cell={7} />
        <BloomStage level={3} mode="day" cell={7} className="另一个" />
        <BloomStage level={3} mode="day" cell={7} />
        <BloomStage level={4} mode="day" cell={7} />
      </>,
      1,
    );
    expect(canvases.draws).toHaveLength(4);
    const flowers = new Set(shown.slice(0, 3).map(({ canvas }) => sourceOf(canvas)));
    expect(flowers.size).toBe(1);
    const [flower] = flowers;
    expect(puts(flower).mock.calls).toHaveLength(1);
    expect([...puts(flower).mock.calls[0][0].data]).toEqual(expectedRaster("sprigStage3", 7, "day"));
    const big = sourceOf(shown[3].canvas);
    expect(big).not.toBe(flower);
    expect(puts(big).mock.calls).toHaveLength(1);

    view?.unmount();
    const [retina] = show(<BloomStage level={3} mode="day" cell={3.5} />, 2);
    expect(sourceOf(retina.canvas)).toBe(flower);
    expect(puts(flower).mock.calls).toHaveLength(1);
    expect(retina.stage.style.width).toBe("31.5px");
    expect(retina.canvas.style.width).toBe("31.5px");

    view?.unmount();
    const [wider] = show(<BloomStage level={3} mode="day" cell={8} />, 1);
    const redrawn = sourceOf(wider.canvas);
    expect(redrawn).not.toBe(flower);
    expect(redrawn.width).toBe(9 * 8);
    expect(puts(redrawn).mock.calls).toHaveLength(1);
  });

  it("重渲染只换类名时不重新栅格化，也不重贴", () => {
    const [{ canvas }] = show(<BloomStage level={2} mode="day" />, 1);
    const before = canvases.draws.length;
    view?.rerender(<BloomStage level={2} mode="day" className="换了类名" />);
    expect(canvases.draws).toHaveLength(before);
    expect(sourceOf(canvas)).toBe(canvases.draws[before - 1].source);
  });

  it("窗口拖到缩放不同的屏幕后按新的每格设备像素重画，外框不变", () => {
    const [{ stage, canvas }] = show(<BloomStage level={2} mode="day" />, 1);
    expect(canvas.width).toBe(9 * 2);

    vi.stubGlobal("devicePixelRatio", 1.5);
    media.set(true);

    expect(stage.style.width).toBe("18px");
    expect(canvas.width).toBe(9 * 3);
    expect(sourceOf(canvas).width).toBe(9 * 3);
  });

  it("纯装饰：外框与画布对读屏隐藏，类名并到外框上", () => {
    const [{ stage, canvas }] = show(<BloomStage level={1} mode="day" className="外部类" />, 1);
    expect(stage.getAttribute("aria-hidden")).toBe("true");
    expect(canvas.getAttribute("aria-hidden")).toBe("true");
    expect(stage.classList.contains("外部类")).toBe(true);
  });

  it("档不在 1 到 4 之间时渲染抛错，什么也不画", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.stubGlobal("devicePixelRatio", 1);
    expect(() => render(<BloomStage level={5 as BloomLevel} mode="day" />)).toThrow("花期图形只有 1 到 4 档，收到 5");
    expect(canvases.draws).toHaveLength(0);
  });

  it("明暗不是日樱或夜樱时渲染抛错，不退回日樱，什么也不画", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.stubGlobal("devicePixelRatio", 1);
    expect(() => render(<BloomStage level={1} mode={"system" as BloomMode} />)).toThrow("花期图形只有日樱、夜樱两种明暗，收到 system");
    expect(canvases.draws).toHaveLength(0);
  });
});

describe("BloomStage 样式", () => {
  // 行内级的外框放进块级流时会撑出一个行框，占位高度取行高与外框高的较大者，可能比 bloomSize 的高多
  it("外框是块级盒，与同目录其他美术件一致，不再设 vertical-align", () => {
    const rule = /(?:^|\n)\.stage \{([^}]*)\}/.exec(CSS);
    if (rule === null) throw new Error("没有 .stage 规则");
    expect(rule[1]).toMatch(/\n {2}display: block;\n/);
    expect(rule[1]).not.toMatch(/vertical-align/);
  });
});
