// 首次启动向导左栏（bg-2）的步骤条：还没用「下一步」离开过的步，步名是 text-2。可点回的步悬停时铺
// --sk-fill-hover 叠层，叠层合成在 bg-2 上之后 text-2 只剩日樱 4.17、夜樱 4.39，所以悬停时步名提到 text。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationOf, readCss, resolveColor, tokensOf, type AppearanceName, type Rgb } from "../../test/contrast";

const css = readCss(new URL("./onboarding.module.css", import.meta.url));

/** 步名跟着整行的字色走：静止与悬停各取这两条规则的字色。 */
const REST = ".railItem";
const HOVER = ".railItem:hover:not(:disabled)";

function grounds(tokens: Map<string, string>): { rest: Rgb; hovered: Rgb } {
  const side = resolveColor(declarationOf(css, ".side", "background"), tokens, [0, 0, 0]);
  return { rest: side, hovered: resolveColor(declarationOf(css, HOVER, "background"), tokens, side) };
}

function ratio(appearance: AppearanceName, selector: string, state: "rest" | "hovered"): number {
  const tokens = tokensOf(appearance);
  const bg = grounds(tokens)[state];
  return contrast(resolveColor(declarationOf(css, selector, "color"), tokens, bg), bg);
}

describe("向导步骤条上可点回的步", () => {
  it.each(Object.keys(APPEARANCES) as AppearanceName[])("%s：步名静止、悬停都不低于 4.5:1", (appearance) => {
    expect(ratio(appearance, REST, "rest")).toBeGreaterThanOrEqual(4.5);
    expect(ratio(appearance, HOVER, "hovered")).toBeGreaterThanOrEqual(4.5);
  });

  it("静止 text-2，悬停提到 text", () => {
    expect(declarationOf(css, REST, "color")).toBe("var(--sk-text-2)");
    expect(declarationOf(css, HOVER, "color")).toBe("var(--sk-text)");
  });

  it("实际对比度：静止日樱 4.90、夜樱 5.94，悬停 11.43 / 10.27", () => {
    expect(ratio("日樱 · 樱粉", REST, "rest")).toBeCloseTo(4.9, 2);
    expect(ratio("夜樱 · 樱粉", REST, "rest")).toBeCloseTo(5.94, 2);
    expect(ratio("日樱 · 樱粉", HOVER, "hovered")).toBeCloseTo(11.43, 2);
    expect(ratio("夜樱 · 樱粉", HOVER, "hovered")).toBeCloseTo(10.27, 2);
  });

  it("text-2 留在叠层上只有日樱 4.17、夜樱 4.39，所以悬停时要提", () => {
    const onOverlay = (appearance: AppearanceName) => {
      const tokens = tokensOf(appearance);
      const bg = grounds(tokens).hovered;
      return contrast(resolveColor("var(--sk-text-2)", tokens, bg), bg);
    };
    expect(onOverlay("日樱 · 樱粉")).toBeCloseTo(4.17, 2);
    expect(onOverlay("夜樱 · 樱粉")).toBeCloseTo(4.39, 2);
  });
});
