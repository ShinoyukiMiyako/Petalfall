// 设置页分区导航卡（--sk-card 叠在窗口底色上）里每项的说明行：静止 text-2；未选项悬停铺 --sk-fill-hover 叠层，
// text-2 在叠层上夜樱只有 4.32:1，悬停时提到 text。「关于」有新版本时说明是强调色，叠层上仍够 4.5:1，不提。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationOf, readCss, resolveColor, tokensOf, type AppearanceName, type Rgb } from "../../test/contrast";

const css = readCss(new URL("./settings.module.css", import.meta.url));
const cardCss = readCss(new URL("../../ui/Card.module.css", import.meta.url));
const appCss = readCss(new URL("../../shell/AppShell.module.css", import.meta.url));

const HOVER = ".navItem:hover:not([data-on])";

/** 说明行的三种样子：静止、悬停（提到 text）、强调色说明被悬停。 */
const HINT = {
  rest: { selector: ".navHint", hovered: false },
  hovered: { selector: `${HOVER} .navHint:not([data-tone])`, hovered: true },
  accentHovered: { selector: '.navHint[data-tone="accent"]', hovered: true },
} as const;

type HintState = keyof typeof HINT;

function cardGround(tokens: Map<string, string>): Rgb {
  const app = resolveColor(declarationOf(appCss, ".app", "background"), tokens, [0, 0, 0]);
  return resolveColor(declarationOf(cardCss, ".card", "background"), tokens, app);
}

function ratio(appearance: AppearanceName, state: HintState): number {
  const tokens = tokensOf(appearance);
  const card = cardGround(tokens);
  const bg = HINT[state].hovered ? resolveColor(declarationOf(css, HOVER, "background"), tokens, card) : card;
  return contrast(resolveColor(declarationOf(css, HINT[state].selector, "color"), tokens, bg), bg);
}

describe("设置分区导航的说明行", () => {
  it.each(Object.keys(APPEARANCES) as AppearanceName[])("%s：静止、悬停、强调色说明被悬停都不低于 4.5:1", (appearance) => {
    const failing = (Object.keys(HINT) as HintState[]).map((state) => ({ state, ratio: Number(ratio(appearance, state).toFixed(2)) })).filter((r) => r.ratio < 4.5);
    expect(failing).toEqual([]);
  });

  it("静止 text-2，未选项悬停提到 text，强调色说明保持 accent-strong", () => {
    expect(declarationOf(css, HINT.rest.selector, "color")).toBe("var(--sk-text-2)");
    expect(declarationOf(css, HINT.hovered.selector, "color")).toBe("var(--sk-text)");
    expect(declarationOf(css, HINT.accentHovered.selector, "color")).toBe("var(--sk-accent-strong)");
  });

  it("实际对比度：静止日樱 5.59、夜樱 5.85，悬停 12.99 / 10.10，强调色说明被悬停 5.22 / 5.55", () => {
    expect(ratio("日樱 · 樱粉", "rest")).toBeCloseTo(5.59, 2);
    expect(ratio("夜樱 · 樱粉", "rest")).toBeCloseTo(5.85, 2);
    expect(ratio("日樱 · 樱粉", "hovered")).toBeCloseTo(12.99, 2);
    expect(ratio("夜樱 · 樱粉", "hovered")).toBeCloseTo(10.1, 2);
    expect(ratio("日樱 · 樱粉", "accentHovered")).toBeCloseTo(5.22, 2);
    expect(ratio("夜樱 · 樱粉", "accentHovered")).toBeCloseTo(5.55, 2);
  });

  it("text-2 留在叠层上只有日樱 4.74、夜樱 4.32，所以悬停时要提", () => {
    const onOverlay = (appearance: AppearanceName) => {
      const tokens = tokensOf(appearance);
      const bg = resolveColor(declarationOf(css, HOVER, "background"), tokens, cardGround(tokens));
      return contrast(resolveColor("var(--sk-text-2)", tokens, bg), bg);
    };
    expect(onOverlay("日樱 · 樱粉")).toBeCloseTo(4.74, 2);
    expect(onOverlay("夜樱 · 樱粉")).toBeCloseTo(4.32, 2);
  });
});

// 选中胶囊是比卡面深一档的中性底：日樱 bg-2；夜樱的 bg-2 与卡面几乎同色，改用 bg-3。选中项的名称、说明与强调色说明都落在它上面。
const PILL = ".navPill";
const NIGHT_PILL = ':global([data-sk-mode="night"]) .navPill';

function pillGround(appearance: AppearanceName): Rgb {
  const tokens = tokensOf(appearance);
  const selector = appearance.startsWith("夜樱") ? NIGHT_PILL : PILL;
  return resolveColor(declarationOf(css, selector, "background"), tokens, cardGround(tokens));
}

const ON_PILL = {
  label: ".navItem",
  hint: ".navHint",
  accentHint: '.navHint[data-tone="accent"]',
} as const;

function pillRatio(appearance: AppearanceName, part: keyof typeof ON_PILL): number {
  const bg = pillGround(appearance);
  return contrast(resolveColor(declarationOf(css, ON_PILL[part], "color"), tokensOf(appearance), bg), bg);
}

describe("设置分区导航的选中胶囊", () => {
  it("日樱 bg-2、夜樱 bg-3，不用强调色淡底", () => {
    expect(declarationOf(css, PILL, "background")).toBe("var(--sk-bg-2)");
    expect(declarationOf(css, NIGHT_PILL, "background")).toBe("var(--sk-bg-3)");
    expect(pillGround("日樱 · 樱粉")).toEqual([0xf5, 0xed, 0xf1]);
    expect(pillGround("夜樱 · 樱粉")).toEqual([0x2d, 0x25, 0x35]);
  });

  it.each(Object.keys(APPEARANCES) as AppearanceName[])("%s：名称、说明、强调色说明在胶囊上都不低于 4.5:1", (appearance) => {
    const failing = (Object.keys(ON_PILL) as (keyof typeof ON_PILL)[]).map((part) => ({ part, ratio: Number(pillRatio(appearance, part).toFixed(2)) })).filter((r) => r.ratio < 4.5);
    expect(failing).toEqual([]);
  });

  it("实际对比度：说明日樱 4.90、夜樱 5.35，强调色说明 5.40 / 6.86，名称 13.44 / 12.50", () => {
    expect(pillRatio("日樱 · 樱粉", "hint")).toBeCloseTo(4.9, 2);
    expect(pillRatio("夜樱 · 樱粉", "hint")).toBeCloseTo(5.35, 2);
    expect(pillRatio("日樱 · 樱粉", "accentHint")).toBeCloseTo(5.4, 2);
    expect(pillRatio("夜樱 · 樱粉", "accentHint")).toBeCloseTo(6.86, 2);
    expect(pillRatio("日樱 · 樱粉", "label")).toBeCloseTo(13.44, 2);
    expect(pillRatio("夜樱 · 樱粉", "label")).toBeCloseTo(12.5, 2);
  });

  // 胶囊与悬停叠层都是中性色、深浅相近，选中项另有图标上的强调色渐变，悬停不碰图标
  it("选中与悬停分得开：悬停叠层只铺在未选项上，选中项的图标叠上强调色渐变", () => {
    expect(HOVER).toContain(":not([data-on])");
    expect(declarationOf(css, HOVER, "background")).toBe("var(--sk-fill-hover)");
    expect(declarationOf(css, ".navIcon::before", "background")).toBe("var(--sk-accent-grad)");
    expect(declarationOf(css, ".navIcon::before", "opacity")).toBe("0");
    expect(declarationOf(css, ".navItem[data-on] .navIcon::before", "opacity")).toBe("1");
    expect(declarationOf(css, ".navItem[data-on] .navIcon", "color")).toBe("var(--sk-accent-ink)");
    for (const appearance of Object.keys(APPEARANCES) as AppearanceName[]) {
      const tokens = tokensOf(appearance);
      const hover = resolveColor(declarationOf(css, HOVER, "background"), tokens, cardGround(tokens));
      expect(pillGround(appearance)).not.toEqual(hover);
    }
  });
});
