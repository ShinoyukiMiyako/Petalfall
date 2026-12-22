// 花期图形夜樱木色的依据：枝在夜樱日格的底上要看得清，又不能比花醒目。底色按日历样式表与令牌现算，
// 改了日格底色、令牌或素材里的木色，这里重新判一遍。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationOf, readCss, resolveColor, tokensOf, type AppearanceName } from "../../test/contrast";
import data from "../blossom-branch.json";
import { hexToRgb } from "./color";

type PaletteKey = keyof typeof data.palette;
type NightKey = keyof typeof data.sprigNight;

const SPRIGS = ["sprigStage1", "sprigStage2", "sprigStage3", "sprigStage4"] as const;
const WOOD_KEYS = new Set(["w", "d", "m", "l", "h"]);
const NIGHT_KEYS = Object.keys(data.sprigNight) as NightKey[];
const NIGHTS = (Object.keys(APPEARANCES) as AppearanceName[]).filter((name) => name.startsWith("夜樱"));

const calendarCss = readCss(new URL("../../ui/CalendarHeatmap.module.css", import.meta.url));

/** 夜樱下日格的底色：日历样式表里夜樱那条规则给的 --day-bg，再按这套外观的令牌解出来。 */
function nightDayGround(appearance: AppearanceName) {
  return resolveColor(declarationOf(calendarCss, ':global(:root[data-sk-mode="night"]) .day', "--day-bg"), tokensOf(appearance), [0, 0, 0]);
}

/**
 * 四档精灵里花与花苞的轮廓色：贴着透明格或画布边的那些格子的颜色键。花醒不醒目看的是它和底色的反差；
 * 花心 C 四面都是花瓣，碰不到底色，不算在内。
 */
function rimKeys(): Set<string> {
  const keys = new Set<string>();
  for (const sprite of SPRIGS) {
    const rows = data.sprites[sprite];
    const empty = (x: number, y: number) => y < 0 || y >= rows.length || x < 0 || x >= rows[y].length || rows[y][x] === ".";
    rows.forEach((row, y) =>
      [...row].forEach((ch, x) => {
        if (ch === "." || WOOD_KEYS.has(ch)) return;
        if (empty(x - 1, y) || empty(x + 1, y) || empty(x, y - 1) || empty(x, y + 1)) keys.add(ch);
      }),
    );
  }
  return keys;
}

const ratio = (hex: string, ground: ReturnType<typeof nightDayGround>) => contrast(hexToRgb(hex), ground);

describe("花期图形的夜樱木色", () => {
  it("花的轮廓色是 L、M、S，花心 C 不贴底色", () => {
    expect([...rimKeys()].sort()).toEqual(["L", "M", "S"]);
  });

  it.each(NIGHTS)("%s：夜樱日格底上，新木色比原木色对比度高出五成以上，主枝 m 不低于 3:1，都低于花的每一种轮廓色，d 仍比 m 暗", (appearance) => {
    const ground = nightDayGround(appearance);
    const flower = Math.min(...[...rimKeys()].map((key) => ratio(data.palette[key as PaletteKey], ground)));
    for (const key of NIGHT_KEYS) {
      const before = ratio(data.palette[key], ground);
      const after = ratio(data.sprigNight[key], ground);
      expect(after / before, key).toBeGreaterThan(1.5);
      expect(after, key).toBeLessThan(flower);
    }
    expect(ratio(data.sprigNight.m, ground)).toBeGreaterThanOrEqual(3);
    expect(ratio(data.sprigNight.d, ground)).toBeLessThan(ratio(data.sprigNight.m, ground));
  });

  it("夜樱 · 樱粉下的数值：底 #372E41，m 由 1.97 提到 3.10，d 由 1.38 提到 2.19，最弱的轮廓色 S 是 4.81", () => {
    const ground = nightDayGround("夜樱 · 樱粉");
    expect(ground).toEqual(hexToRgb("#372E41"));
    const pinned: [string, string, number][] = [
      ["原木色 m", data.palette.m, 1.97],
      ["原木色 d", data.palette.d, 1.385],
      ["夜樱木色 m", data.sprigNight.m, 3.102],
      ["夜樱木色 d", data.sprigNight.d, 2.19],
      ["轮廓色 S", data.palette.S, 4.814],
    ];
    for (const [name, hex, expected] of pinned) expect(ratio(hex, ground), `${name} ${hex}`).toBeCloseTo(expected, 2);
  });
});
