// 资源详情里只靠样式表实现的动效约定。jsdom 不算样式，这里直接读样式表核对。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("./detail.module.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** 选择器（逗号分组里的任一个）对应的声明，按属性名取值；同一个选择器出现多次时后面的覆盖前面的。 */
function decls(selector: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!m[1].split(",").some((s) => s.trim() === selector)) continue;
    for (const part of m[2].split(";")) {
      const at = part.indexOf(":");
      if (at >= 0) out.set(part.slice(0, at).trim(), part.slice(at + 1).trim().replace(/\s+/g, " "));
    }
  }
  return out;
}

describe("版本列表的「加载更多」", () => {
  it("按类名居中：不论后面跟不跟截断说明都不被拉成整行宽，样式表里不再有按排位认按钮的选择器", () => {
    expect(decls(".loadMore").get("align-self")).toBe("center");
    expect(css).not.toMatch(/\.versions\s*>[^{}]*:last-child/);
  });
});

describe("窄窗口下的两栏", () => {
  const COMPACT = ':global(:root[data-sk-tier="compact"])';

  it("右栏收到 300 仍与介绍并排、照旧吸顶，统计条仍是一行五项", () => {
    expect(decls(`${COMPACT} .bodyGrid`).get("grid-template-columns")).toBe("minmax(0, 1fr) 300px");
    expect(decls(".sideColumn").get("position")).toBe("sticky");
    expect(decls(".stats").get("grid-template-columns")).toBe("repeat(5, minmax(0, 1fr))");
    expect(decls(`${COMPACT} .sideColumn`).size + decls(`${COMPACT} .stats`).size).toBe(0);
  });
});

describe("目标实例的原因", () => {
  it("中文最多折两行、英文三行（窄窗口右栏更窄，四行），不是一行截断", () => {
    expect(decls(':global(:root[data-sk-tier="compact"]) .targetReason:lang(en)').get("-webkit-line-clamp")).toBe("4");
    expect(decls(".targetReason").get("white-space")).toBe("normal");
    expect(decls(".targetReason").get("-webkit-line-clamp")).toBe("2");
    expect(decls(".targetReason:lang(en)").get("-webkit-line-clamp")).toBe("3");
  });
});

describe("换参数重取期间旧内容压暗", () => {
  it("与全站同一种：透明度取禁用令牌，压暗走退场时长、恢复走入场时长，只过渡透明度", () => {
    expect(decls(".dimmable[data-stale]").get("opacity")).toBe("var(--sk-disabled)");
    expect(decls(".dimmable[data-stale]").get("transition")).toBe("opacity var(--sk-dur-out) var(--sk-ease-in)");
    expect(decls(".dimmable").get("transition")).toBe("opacity var(--sk-dur-in) var(--sk-ease-out)");
  });
});
