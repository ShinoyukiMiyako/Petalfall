// 标签条胶囊变体的选中块与卡片头的图标底座用中性底，强调色只留在胶囊选中项的字上。
// 两处的底都是不透明色，字与图标直接与底算对比度；图标与字同色，统一按 4.5:1 核。
// 设置页分区导航的选中胶囊也是中性底，与悬停叠层深浅相近，靠一圈 1px 描边与悬停区分。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationOf, declarationsOf, readCss, resolveColor, tokensOf, type AppearanceName, type Rgb } from "../test/contrast";

const tabsCss = readCss(new URL("./Tabs.module.css", import.meta.url));
const segmentCss = readCss(new URL("./SegmentedControl.module.css", import.meta.url));
const headerCss = readCss(new URL("./CardHeader.module.css", import.meta.url));
const consoleCss = readCss(new URL("./LogConsole.module.css", import.meta.url));
const cardCss = readCss(new URL("./Card.module.css", import.meta.url));
const shellCss = readCss(new URL("../shell/AppShell.module.css", import.meta.url));
const settingsCss = readCss(new URL("../pages/settings/settings.module.css", import.meta.url));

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

describe("设置页分区导航的选中胶囊", () => {
  const PILL_SELECTOR = ".navPill";
  const NIGHT_PILL = `${NIGHT} ${PILL_SELECTOR}`;
  const HOVER = ".navItem:hover:not([data-on])";

  /** 导航卡的底：卡面叠在窗口底色上。 */
  const cardGround = (tokens: Map<string, string>): Rgb =>
    resolveColor(declarationOf(cardCss, ".card", "background"), tokens, resolveColor(declarationOf(shellCss, ".app", "background"), tokens, BLACK));

  /** 分段控件选中块的外环是 box-shadow 的最后一层「0 0 0 1px 色」，取出其中的色。 */
  const thumbRingColor = (selector: string): string => {
    const shadow = declarationOf(segmentCss, selector, "box-shadow");
    const m = /, 0 0 0 1px (var\(--sk-[a-z0-9-]+\))$/.exec(shadow);
    if (m === null) throw new Error(`${selector} 的 box-shadow 末层不是 1px 外环：${shadow}`);
    return m[1];
  };

  /** 某种外观下选中胶囊的描边色：日樱取 border 简写里的色，夜樱取覆盖它的 border-color。 */
  const ringToken = (appearance: AppearanceName): string => {
    if (isNight(appearance)) return declarationOf(settingsCss, NIGHT_PILL, "border-color");
    const border = declarationOf(settingsCss, PILL_SELECTOR, "border");
    const m = /^1px solid (var\(--sk-[a-z0-9-]+\))$/.exec(border);
    if (m === null) throw new Error(`选中胶囊的描边不是 1px 实线：${border}`);
    return m[1];
  };

  it("日樱 bg-2 加 1px line 描边，夜樱 bg-3 加 line-2，描边算在盒内；描边色与分段控件选中块的相同，不用强调色", () => {
    const day = declarationsOf(settingsCss, PILL_SELECTOR);
    expect([day.get("box-sizing"), day.get("border"), day.get("background")]).toEqual(["border-box", "1px solid var(--sk-line)", "var(--sk-bg-2)"]);
    expect(declarationOf(settingsCss, NIGHT_PILL, "border-color")).toBe("var(--sk-line-2)");
    expect(declarationOf(settingsCss, NIGHT_PILL, "background")).toBe("var(--sk-bg-3)");
    expect(ringToken("日樱 · 樱粉")).toBe(thumbRingColor(".thumb"));
    expect(ringToken("夜樱 · 樱粉")).toBe(thumbRingColor(`${NIGHT} .thumb`));
    expect(accentFree(settingsCss, PILL_SELECTOR)).toEqual([]);
    expect(accentFree(settingsCss, NIGHT_PILL)).toEqual([]);
  });

  it("选中与悬停分得开：悬停规则只铺 fill-hover 叠层，不带描边；描边只在选中胶囊上", () => {
    expect([...declarationsOf(settingsCss, HOVER)]).toEqual([["background", "var(--sk-fill-hover)"]]);
    expect(APPEARANCE_NAMES.map(ringToken)).toEqual(["var(--sk-line)", "var(--sk-line)", "var(--sk-line)", "var(--sk-line-2)", "var(--sk-line-2)", "var(--sk-line-2)"]);
  });

  // 胶囊底与卡面的对比低于悬停叠层与卡面的对比，单看底色选中项反而不如悬停项显眼；描边把选中项的边缘提到悬停叠层之上
  const groundRatios = (appearance: AppearanceName) => {
    const tokens = tokensOf(appearance);
    const card = cardGround(tokens);
    const pill = resolveColor(effective(settingsCss, PILL_SELECTOR, "background", appearance), tokens, card);
    const ring = resolveColor(ringToken(appearance), tokens, pill);
    const hover = resolveColor(declarationOf(settingsCss, HOVER, "background"), tokens, card);
    return { pill: round(contrast(pill, card)), ring: round(contrast(ring, card)), hover: round(contrast(hover, card)) };
  };

  it("与卡面的对比：描边日樱 1.21、夜樱 1.47，高于悬停叠层的 1.18 / 1.35；胶囊底只有 1.14 / 1.09", () => {
    const day = { pill: 1.14, ring: 1.21, hover: 1.18 };
    const night = { pill: 1.09, ring: 1.47, hover: 1.35 };
    expect(APPEARANCE_NAMES.map(groundRatios)).toEqual([day, day, day, night, night, night]);
  });
});
