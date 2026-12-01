import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import data from "../blossom-branch.json";
import {
  BLOSSOMS,
  BRANCH_PALETTE,
  branchCell,
  branchLayout,
  paintBranch,
  paletteWith,
  placeBlossoms,
  placePetals,
  rasterizeBranch,
  SMALL_BLOSSOMS,
  spriteVariant,
  type BranchArt,
  type SpriteName,
  type Tint,
} from "./branch-art";
import { PETAL_GLYPHS, type PetalTone } from "./petal-glyphs";

const KEYS = Object.keys(data.palette);
const SPRITE_NAMES = Object.keys(data.sprites) as SpriteName[];
const valueOf = (key: string) => KEYS.indexOf(key) + 1;
const keyOf = (value: number) => (value === 0 ? null : KEYS[value - 1]);
const WOOD = new Set(["w", "d", "m", "l", "h"]);

/** 5 处用法的框尺寸（含各尺寸档）。 */
const FRAMES = [
  [248, 200],
  [272, 200],
  [260, 170],
  [210, 150],
  [250, 175],
  [150, 110],
  [150, 96],
] as const;

const DPRS = [1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];

/** 被花或花瓣盖住的格子：这些格子的颜色不出自树皮。 */
function stampedCells(art: BranchArt): Set<number> {
  const covered = new Set<number>();
  for (const b of art.blossoms) {
    spriteVariant(b.sprite, b.tint, b.mirror).forEach((line, y) =>
      line.forEach((key, x) => {
        if (key !== null) covered.add((b.y + y) * art.cols + b.x + x);
      }),
    );
  }
  for (const p of art.petals) {
    const glyph = PETAL_GLYPHS[p.glyph];
    for (let y = 0; y < glyph.height; y++) {
      for (let x = 0; x < glyph.width; x++) if (glyph.cells[y * glyph.width + x] !== 0) covered.add((p.y + y) * art.cols + p.x + x);
    }
  }
  return covered;
}

describe("branchCell", () => {
  it.each([
    [1, 3],
    [1.25, 4],
    [1.5, 5],
    [1.75, 5],
    [2, 6],
    [2.5, 8],
    [3, 9],
  ])("缩放比 %d：每格 %d 设备像素", (dpr, cell) => {
    expect(branchCell(dpr)).toBe(cell);
  });

  it("缩放比不是正数时抛错", () => {
    expect(() => branchCell(0)).toThrow("设备像素比必须为正：0");
    expect(() => branchCell(Number.NaN)).toThrow("设备像素比必须为正");
  });
});

describe("blossom-branch.json", () => {
  // 其余断言的期望值大多从这份 JSON 现算，改了精灵照样通过，只有摘要守得住。按解析后的对象算，不受换行符与缩进影响；
  // 摘要不是素材本身，钉在代码里不会把素材数据带回来
  it("内容摘要钉死：改动素材即有意重绘，须同时更新摘要，新素材按素材许可另行发布", () => {
    expect(createHash("sha256").update(JSON.stringify(data)).digest("hex")).toBe("291a75267c7c6894e047218877ff5e729bff36376f5d49edfde274592924a21d");
  });

  it("调色板全是 #RRGGBB，精灵每行等宽、只用调色板里的键", () => {
    for (const hex of Object.values(data.palette)) expect(hex).toMatch(/^#[0-9A-F]{6}$/);
    for (const name of SPRITE_NAMES) {
      const rows = data.sprites[name];
      for (const row of rows) {
        expect(row.length, name).toBe(rows[0].length);
        for (const ch of row) expect(ch === "." || KEYS.includes(ch), `${name} 的 ${ch}`).toBe(true);
      }
    }
  });

  it("调色板分量按十六进制换算", () => {
    expect(BRANCH_PALETTE[valueOf("w") - 1]).toEqual([74, 37, 57]);
    expect(BRANCH_PALETTE[valueOf("O") - 1]).toEqual([169, 87, 138]);
    expect(BRANCH_PALETTE[valueOf("H") - 1]).toEqual([255, 234, 244]);
    expect(BRANCH_PALETTE[valueOf("p4") - 1]).toEqual([207, 48, 128]);
    expect(BRANCH_PALETTE[valueOf("C") - 1]).toEqual([199, 59, 126]);
  });
});

describe("spriteVariant", () => {
  /** 写成字面表：色调换错时，从同一份映射推出的期望值发现不了。 */
  const EXPECTED: Record<Tint, Record<string, string>> = {
    base: {},
    pale: { S: "M", M: "L", L: "H" },
    deep: { H: "L", L: "M", M: "S" },
  };

  it.each(["base", "pale", "deep"] as const)("%s：花瓣色按表换一阶，描边、花心与木色不动", (tint) => {
    for (const name of SPRITE_NAMES) {
      const rows = data.sprites[name];
      const grid = spriteVariant(name, tint, false);
      rows.forEach((row, y) =>
        [...row].forEach((ch, x) => {
          const want = ch === "." ? null : (EXPECTED[tint][ch] ?? ch);
          expect(grid[y][x], `${name} (${x}, ${y})`).toBe(want);
        }),
      );
    }
  });

  it("镜像逐行左右翻转", () => {
    const plain = spriteVariant("flower11", "deep", false);
    const mirrored = spriteVariant("flower11", "deep", true);
    plain.forEach((line, y) => expect(mirrored[y]).toEqual([...line].reverse()));
  });
});

describe("paintBranch", () => {
  it("格数 = 框边长 ÷ 每格边长，向下取整", () => {
    for (let round = 0; round < 12; round++) {
      const width = 120 + Math.floor(Math.random() * 200);
      const height = 80 + Math.floor(Math.random() * 160);
      const cell = branchCell(1 + Math.random() * 2) / (1 + Math.random() * 2);
      const art = paintBranch(width, height, cell);
      expect([art.cols, art.rows], `${width}x${height} 每格 ${cell}`).toEqual([Math.floor(width / cell), Math.floor(height / cell)]);
      expect(art.cells.length).toBe(art.cols * art.rows);
      expect(Math.max(...art.cells)).toBeLessThanOrEqual(KEYS.length);
    }
  });

  it("同样的输入画出逐格相同的图，中间画过别的尺寸也一样", () => {
    const a = paintBranch(250, 175, 3.2);
    paintBranch(150, 96, 4 / 1.25);
    const b = paintBranch(250, 175, 3.2);
    expect(Array.from(a.cells)).toEqual(Array.from(b.cells));
    // 两幅全透明的图也逐格相同，所以还要求树皮的描边、暗部、中间调、亮部、高光五阶都画了出来
    const keys = new Set(Array.from(a.cells, keyOf));
    for (const key of WOOD) expect(keys.has(key), key).toBe(true);
  });

  /** 每根分枝中段的一点（基准 px），离主枝和花都够远：这一格只能由这根分枝画出来。 */
  const TWIG_POINTS = [
    [121.6, 71.7],
    [187.5, 105.9],
    [63.1, 119.2],
    [200.5, 61.8],
  ] as const;

  it("四根分枝都画了出来：各框、各缩放比下，分枝中段的格子是木色", () => {
    for (const dpr of DPRS) {
      const cell = branchCell(dpr) / dpr;
      for (const [width, height] of FRAMES) {
        const art = paintBranch(width, height, cell);
        const layout = branchLayout(width, height, cell);
        TWIG_POINTS.forEach(([x, y], i) => {
          const col = Math.floor((layout.offsetX + x * layout.scale) / cell);
          const row = Math.floor((layout.offsetY + y * layout.scale) / cell);
          const key = keyOf(art.cells[row * art.cols + col]);
          expect(key !== null && WOOD.has(key), `${width}x${height} 缩放比 ${dpr} 的第 ${i + 1} 根分枝 (${col}, ${row}) 是 ${key}`).toBe(true);
        });
      }
    }
  });

  it("150 x 96 的枝全是细枝：外缘上沿描 m、下沿描 d，不描最暗的 w", () => {
    for (const dpr of DPRS) {
      const cell = branchCell(dpr) / dpr;
      const art = paintBranch(150, 96, cell);
      const covered = stampedCells(art);
      const clear = (x: number, y: number) => x >= 0 && y >= 0 && x < art.cols && y < art.rows && art.cells[y * art.cols + x] === 0;
      const edges: string[] = [];
      const top = { total: 0, m: 0 };
      const bottom = { total: 0, d: 0 };
      for (let y = 0; y < art.rows; y++) {
        for (let x = 0; x < art.cols; x++) {
          const at = y * art.cols + x;
          const key = keyOf(art.cells[at]);
          if (key === null || !WOOD.has(key) || covered.has(at)) continue;
          if (!(clear(x - 1, y) || clear(x + 1, y) || clear(x, y - 1) || clear(x, y + 1))) continue;
          edges.push(key);
          if (clear(x, y - 1) && !clear(x, y + 1)) {
            top.total++;
            if (key === "m") top.m++;
          }
          if (clear(x, y + 1) && !clear(x, y - 1)) {
            bottom.total++;
            if (key === "d") bottom.d++;
          }
        }
      }
      const where = `缩放比 ${dpr}`;
      expect(new Set(edges), where).toEqual(new Set(["m", "d"]));
      expect(edges.length, where).toBeGreaterThan(60);
      // 上下之分取的是格子落在骨架哪一侧，斜走的细枝偶有一两格只露上沿却在骨架下侧，所以按九成判
      expect(top.m / top.total, where).toBeGreaterThanOrEqual(0.9);
      expect(bottom.d / bottom.total, where).toBeGreaterThanOrEqual(0.9);
    }
  });

  it("框比构图宽时主枝仍从左缘伸进来，框边那一列不描边", () => {
    const art = paintBranch(360, 150, 3);
    const column = Array.from({ length: art.rows }, (_, y) => keyOf(art.cells[y * art.cols]));
    const wood = column.flatMap((key, y) => (key !== null && WOOD.has(key) ? [y] : []));
    expect(wood.length).toBeGreaterThanOrEqual(3);
    expect(wood[wood.length - 1] - wood[0] + 1).toBe(wood.length);
    expect(column[wood[0]]).toBe("w");
    expect(column[wood[wood.length - 1]]).toBe("w");
    expect(wood.slice(1, -1).some((y) => column[y] !== "w")).toBe(true);
  });

  it("常规框开十样花，缩放比低于 0.8 的小框只留五样", () => {
    const regular = paintBranch(248, 200, 3).blossoms.map((b) => b.sprite);
    expect(regular).toEqual(["bud", "flower9", "half", "flower11", "half", "budTilt", "flower13", "flower9", "flower9down", "bud"]);
    expect(regular).toEqual(BLOSSOMS.map((b) => b.sprite));
    const small = paintBranch(150, 96, 3).blossoms.map((b) => b.sprite);
    expect(small).toEqual(["half", "flower11", "flower9down", "bud", "flower9"]);
    expect(small).toEqual(SMALL_BLOSSOMS.map((b) => b.sprite));
  });

  it("同一枝上的花不雷同：形状、色调、镜像三样组合两两不同", () => {
    for (const list of [BLOSSOMS, SMALL_BLOSSOMS]) {
      const looks = list.map((b) => `${b.sprite}/${b.tint}/${b.mirror}`);
      expect(new Set(looks).size).toBe(looks.length);
    }
  });

  it("5 处用法的框在常见缩放比下，没有一朵花被框边裁掉", () => {
    for (const dpr of DPRS) {
      const cell = branchCell(dpr) / dpr;
      for (const [width, height] of FRAMES) {
        const layout = branchLayout(width, height, cell);
        for (const b of placeBlossoms(layout)) {
          const where = `${width}x${height} 缩放比 ${dpr} 的 ${b.sprite}`;
          expect(b.x, where).toBeGreaterThanOrEqual(0);
          expect(b.y, where).toBeGreaterThanOrEqual(0);
          expect(b.x + b.width, where).toBeLessThanOrEqual(layout.cols);
          expect(b.y + b.height, where).toBeLessThanOrEqual(layout.rows);
        }
      }
    }
  });

  it("5 处用法的框在常见缩放比下，没有一片花瓣被框边裁掉", () => {
    for (const dpr of DPRS) {
      const cell = branchCell(dpr) / dpr;
      for (const [width, height] of FRAMES) {
        const layout = branchLayout(width, height, cell);
        for (const p of placePetals(layout)) {
          const where = `${width}x${height} 缩放比 ${dpr} 的 ${p.glyph}`;
          expect([p.width, p.height], where).toEqual([PETAL_GLYPHS[p.glyph].width, PETAL_GLYPHS[p.glyph].height]);
          expect(p.x, where).toBeGreaterThanOrEqual(0);
          expect(p.y, where).toBeGreaterThanOrEqual(0);
          expect(p.x + p.width, where).toBeLessThanOrEqual(layout.cols);
          expect(p.y + p.height, where).toBeLessThanOrEqual(layout.rows);
        }
      }
    }
  });

  it("紧凑档头图 150 x 110、缩放比 1.25：右下那片小瓣按构图会探出右缘两列，夹回来贴着右缘", () => {
    const layout = branchLayout(150, 110, 4 / 1.25);
    const petal = placePetals(layout)[3];
    expect([petal.glyph, petal.tone]).toEqual(["P4", "light"]);
    expect([layout.cols, petal.x, petal.width]).toEqual([46, 42, 4]);
  });

  /** 花瓣格值 1 主色、2 亮部、3 暗部，各色调取花瓣五阶里的哪一阶。写成字面表，换错了才查得出来。 */
  const PETAL_KEYS: Record<PetalTone, readonly [null, string, string, string]> = {
    light: [null, "p1", "p0", "p2"],
    mid: [null, "p2", "p1", "p3"],
    deep: [null, "p3", "p2", "p4"],
  };

  it.each(FRAMES)("%d x %d：五片花瓣画在最上层，没被后画的花瓣压住的格子逐格等于字模按色调换出的键", (width, height) => {
    const art = paintBranch(width, height, 3);
    expect(art.petals.map((p) => `${p.glyph}/${p.tone}`)).toEqual(["P2/mid", "P4/light", "P5/deep", "P4/light", "P5/mid"]);
    const covered = new Set<number>();
    for (let i = art.petals.length - 1; i >= 0; i--) {
      const p = art.petals[i];
      const glyph = PETAL_GLYPHS[p.glyph];
      for (let y = 0; y < glyph.height; y++) {
        for (let x = 0; x < glyph.width; x++) {
          const key = PETAL_KEYS[p.tone][glyph.cells[y * glyph.width + x]];
          if (key === null) continue;
          const at = (p.y + y) * art.cols + p.x + x;
          if (!covered.has(at)) expect(keyOf(art.cells[at]), `${p.glyph} (${x}, ${y})`).toBe(key);
          covered.add(at);
        }
      }
    }
  });

  it.each(FRAMES)("%d x %d：每朵花没被后画的花压住的格子与精灵逐格相同", (width, height) => {
    const art = paintBranch(width, height, 3);
    const covered = new Set<number>();
    for (let i = art.blossoms.length - 1; i >= 0; i--) {
      const b = art.blossoms[i];
      spriteVariant(b.sprite, b.tint, b.mirror).forEach((line, y) =>
        line.forEach((key, x) => {
          if (key === null) return;
          const at = (b.y + y) * art.cols + b.x + x;
          if (!covered.has(at)) expect(keyOf(art.cells[at]), `${b.sprite} (${x}, ${y})`).toBe(key);
          covered.add(at);
        }),
      );
    }
  });
});

describe("rasterizeBranch", () => {
  it("每格整块复制成 cell × cell 个设备像素，透明格留空", () => {
    const art = paintBranch(210, 150, 3);
    const cell = 4;
    const pixels = rasterizeBranch(art, cell);
    expect([pixels.width, pixels.height]).toEqual([art.cols * cell, art.rows * cell]);
    for (let round = 0; round < 400; round++) {
      const x = Math.floor(Math.random() * pixels.width);
      const y = Math.floor(Math.random() * pixels.height);
      const value = art.cells[Math.floor(y / cell) * art.cols + Math.floor(x / cell)];
      const at = (y * pixels.width + x) * 4;
      const rgba = [...pixels.data.slice(at, at + 4)];
      expect(rgba, `(${x}, ${y})`).toEqual(value === 0 ? [0, 0, 0, 0] : [...BRANCH_PALETTE[value - 1], 255]);
    }
  });

  it("随机尺寸下只有调色板颜色，不产生插值色", () => {
    const allowed = new Set(["0,0,0,0", ...BRANCH_PALETTE.map((rgb) => `${rgb.join()},255`)]);
    for (let round = 0; round < 4; round++) {
      const art = paintBranch(150 + Math.floor(Math.random() * 130), 96 + Math.floor(Math.random() * 110), 3);
      const pixels = rasterizeBranch(art, 2 + Math.floor(Math.random() * 4));
      for (let at = 0; at < pixels.data.length; at += 4) {
        const color = pixels.data.slice(at, at + 4).join();
        if (!allowed.has(color)) throw new Error(`调色板之外的颜色 ${color}`);
      }
    }
  });

  it("每格设备像素不是正整数时抛错", () => {
    const art = paintBranch(150, 96, 3);
    expect(() => rasterizeBranch(art, 0)).toThrow("每格设备像素必须是正整数：0");
    expect(() => rasterizeBranch(art, 2.5)).toThrow("每格设备像素必须是正整数：2.5");
  });

  it("传入换过色的调色板：换掉的键画成新颜色，其余格子与默认调色板逐像素相同", () => {
    const art = paintBranch(210, 150, 3);
    const cell = 2;
    const base = rasterizeBranch(art, cell);
    const pixels = rasterizeBranch(art, cell, paletteWith({ m: "#123456", S: "#ABCDEF" }));
    const changed = { m: 0, S: 0 };
    for (let gy = 0; gy < art.rows; gy++) {
      for (let gx = 0; gx < art.cols; gx++) {
        const key = keyOf(art.cells[gy * art.cols + gx]);
        const at = (gy * cell * pixels.width + gx * cell) * 4;
        const rgba = [...pixels.data.slice(at, at + 4)];
        const where = `(${gx}, ${gy}) ${String(key)}`;
        if (key === "m" || key === "S") {
          changed[key]++;
          expect(rgba, where).toEqual(key === "m" ? [0x12, 0x34, 0x56, 255] : [0xab, 0xcd, 0xef, 255]);
        } else {
          expect(rgba, where).toEqual([...base.data.slice(at, at + 4)]);
        }
      }
    }
    // 这幅图里树皮的中间色与花瓣的最深一阶都有，两种换色都确实落到了格子上
    expect(changed.m).toBeGreaterThan(0);
    expect(changed.S).toBeGreaterThan(0);
  });

  it("调色板色数与花枝调色板不同时抛错", () => {
    const art = paintBranch(150, 96, 3);
    expect(() => rasterizeBranch(art, 2, BRANCH_PALETTE.slice(1))).toThrow(`调色板应有 ${KEYS.length} 色，实为 ${KEYS.length - 1}`);
  });
});

describe("paletteWith", () => {
  it("只换列出的键，下标不变，花枝调色板本身不动", () => {
    const before = BRANCH_PALETTE.map((rgb) => [...rgb]);
    const palette = paletteWith({ d: "#010203", h: "#FFFEFD" });
    expect(palette).toHaveLength(KEYS.length);
    KEYS.forEach((key, i) => {
      if (key === "d") expect(palette[i]).toEqual([1, 2, 3]);
      else if (key === "h") expect(palette[i]).toEqual([255, 254, 253]);
      else expect(palette[i], key).toEqual(BRANCH_PALETTE[i]);
    });
    expect(BRANCH_PALETTE.map((rgb) => [...rgb])).toEqual(before);
    expect(paletteWith({})).toEqual(BRANCH_PALETTE);
  });

  it("键不在调色板里、色值不是 #RRGGBB 时抛错", () => {
    expect(() => paletteWith({ q: "#000000" })).toThrow("花枝调色板里没有「q」");
    expect(() => paletteWith({ m: "#12345" })).toThrow("调色板颜色应为 #RRGGBB，实为 #12345");
  });
});
