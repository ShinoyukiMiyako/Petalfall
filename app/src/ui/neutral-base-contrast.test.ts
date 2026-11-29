// 标签条胶囊变体的选中块与卡片头的图标底座用中性底，强调色只留在胶囊选中项的字上。
// 两处的底都是不透明色，字与图标直接与底算对比度；图标与字同色，统一按 4.5:1 核。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationOf, declarationsOf, readCss, resolveColor, tokensOf, type AppearanceName, type Rgb } from "../test/contrast";

const tabsCss = readCss(new URL("./Tabs.module.css", import.meta.url));
const segmentCss = readCss(new URL("./SegmentedControl.module.css", import.meta.url));
const headerCss = readCss(new URL("./CardHeader.module.css", import.meta.url));
const consoleCss = readCss(new URL("./LogConsole.module.css", import.meta.url));

const NIGHT = ':global([data-sk-mode="night"])';
const PILL = '.list[data-variant="pill"]';
const INDICATOR = `${PILL} .indicator`;
const SELECTED = `${PILL} .tab[aria-selected="true"]`;
const BLACK: Rgb = [0, 0, 0];
const APPEARANCE_NAMES = Object.keys(APPEARANCES) as AppearanceName[];

const isNight = (appearance: AppearanceName) => appearance.startsWith("夜樱");
const round = (n: number) => Number(n.toFixed(2));

/** 某种外观下生效的声明：夜樱另有一条覆盖规则时取它的值。 */
function effective(css: string, selector: string, property: string, appearance: AppearanceName): string {
  return isNight(appearance) ? declarationOf(css, `${NIGHT} ${selector}`, property) : declarationOf(css, selector, property);
}

const accentFree = (css: string, selector: string) => [...declarationsOf(css, selector).values()].filter((v) => v.includes("--sk-accent"));

describe("标签条胶囊变体的选中块", () => {
  it("日樱表面色、夜樱 bg-3，小阴影加 1px 描边；描边画在块内，不用强调色淡底", () => {
    expect(declarationOf(tabsCss, INDICATOR, "background")).toBe("var(--sk-surface)");
    expect(declarationOf(tabsCss, INDICATOR, "box-shadow")).toBe("var(--sk-shadow-sm), inset 0 0 0 1px var(--sk-line)");
    expect(declarationOf(tabsCss, `${NIGHT} ${INDICATOR}`, "background")).toBe("var(--sk-bg-3)");
    expect(declarationOf(tabsCss, `${NIGHT} ${INDICATOR}`, "box-shadow")).toBe("var(--sk-shadow-sm), inset 0 0 0 1px var(--sk-line-2)");
    expect(accentFree(tabsCss, INDICATOR)).toEqual([]);
    expect(accentFree(tabsCss, `${NIGHT} ${INDICATOR}`)).toEqual([]);
  });

  it("底色、阴影与描边色和分段控件的选中块相同，只是描边从外扩改成内描", () => {
    for (const selector of ["", `${NIGHT} `]) {
      expect(declarationOf(tabsCss, `${selector}${INDICATOR}`, "background")).toBe(declarationOf(segmentCss, `${selector}.thumb`, "background"));
      expect(declarationOf(tabsCss, `${selector}${INDICATOR}`, "box-shadow").replace("inset ", "")).toBe(declarationOf(segmentCss, `${selector}.thumb`, "box-shadow"));
    }
  });

  it("选中项的字仍是 accent-strong；悬停只把字提到 text、不铺底，选中与悬停分得开；焦点环不变", () => {
    expect(declarationOf(tabsCss, SELECTED, "color")).toBe("var(--sk-accent-strong)");
    expect([...declarationsOf(tabsCss, ".tab:hover:not(:disabled)")]).toEqual([["color", "var(--sk-text)"]]);
    expect(declarationOf(tabsCss, `${PILL} .tab:focus-visible`, "box-shadow")).toBe("var(--sk-focus)");
  });

  const selectedRatio = (appearance: AppearanceName) => {
    const tokens = tokensOf(appearance);
    const block = resolveColor(effective(tabsCss, INDICATOR, "background", appearance), tokens, BLACK);
    return contrast(resolveColor(declarationOf(tabsCss, SELECTED, "color"), tokens, block), block);
  };

  it.each(APPEARANCE_NAMES)("%s：选中项的字在选中块上不低于 4.5:1", (appearance) => {
    expect(selectedRatio(appearance)).toBeGreaterThanOrEqual(4.5);
  });

  it("实际对比度：日樱樱粉 6.21、紫水晶 6.07、青苔 6.14，夜樱 6.86 / 7.41 / 8.66", () => {
    expect(APPEARANCE_NAMES.map((a) => [a, round(selectedRatio(a))])).toEqual([
      ["日樱 · 樱粉", 6.21],
      ["日樱 · 紫水晶", 6.07],
      ["日樱 · 青苔", 6.14],
      ["夜樱 · 樱粉", 6.86],
      ["夜樱 · 紫水晶", 7.41],
      ["夜樱 · 青苔", 8.66],
    ]);
  });
});

describe("卡片头的图标底座", () => {
  it("bg-2 底、text-2 图标，与日志台头部图标的常态底座相同；不用强调色", () => {
    expect(declarationOf(headerCss, ".icon", "background")).toBe("var(--sk-bg-2)");
    expect(declarationOf(headerCss, ".icon", "color")).toBe("var(--sk-text-2)");
    expect(declarationOf(headerCss, ".icon", "background")).toBe(declarationOf(consoleCss, ".headIcon", "background"));
    expect(declarationOf(headerCss, ".icon", "color")).toBe(declarationOf(consoleCss, ".headIcon", "color"));
    expect(accentFree(headerCss, ".icon")).toEqual([]);
  });

  const iconRatio = (appearance: AppearanceName) => {
    const tokens = tokensOf(appearance);
    const base = resolveColor(declarationOf(headerCss, ".icon", "background"), tokens, BLACK);
    return contrast(resolveColor(declarationOf(headerCss, ".icon", "color"), tokens, base), base);
  };

  it.each(APPEARANCE_NAMES)("%s：图标在底座上不低于 4.5:1", (appearance) => {
    expect(iconRatio(appearance)).toBeGreaterThanOrEqual(4.5);
  });

  it("实际对比度不随强调色变：日樱 4.90，夜樱 5.94", () => {
    expect(APPEARANCE_NAMES.map((a) => round(iconRatio(a)))).toEqual([4.9, 4.9, 4.9, 5.94, 5.94, 5.94]);
  });
});
