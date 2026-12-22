// 发现页结果区与工具条的版式约定。jsdom 不做布局，这里直接读样式表核对：哪些地方靠预留位置做到「数据晚到、状态切换时不挤动」，
// 哪些地方只许动透明度。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("./discover.module.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** 选择器恰好是 selector 的那些规则里的声明，后写的覆盖先写的。@keyframes 里的帧不算规则。 */
function declarations(selector: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const rule of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const selectors = rule[1].split(",").map((s) => s.trim());
    if (!selectors.includes(selector)) continue;
    for (const decl of rule[2].split(";")) {
      const at = decl.indexOf(":");
      if (at < 0) continue;
      out.set(decl.slice(0, at).trim(), decl.slice(at + 1).trim().replace(/\s+/g, " "));
    }
  }
  return out;
}

function value(selector: string, property: string): string | undefined {
  return declarations(selector).get(property);
}

describe("骨架卡与结果卡逐行同高", () => {
  it("摘要两行的上边距与行高与结果卡的摘要一致", () => {
    expect(value(".skeletonSummary", "margin")).toBe(value(".cardSummary", "margin"));
    expect(value(".skeletonSummary", "line-height")).toBe(value(".cardSummary", "line-height"));
    // 结果卡的摘要固定两行高：骨架画两行，两边一样高
    expect(value(".cardSummary", "min-height")).toBe("calc(var(--sk-lh-small) * 2)");
  });

  it("骨架网格的行按 1fr 等高：只画头一屏的骨架卡，空着的格子照样占住一整页的高度", () => {
    expect(value(".skeletonGrid", "grid-auto-rows")).toBe("1fr");
    expect(value(".skeletonSlot", "visibility")).toBe("hidden");
  });

  it("底栏的加载器只露一行：全部名称排不下时折到第二行裁掉，由不占自然宽度的简写顶上，底栏不变高", () => {
    expect(value(".cardLoaders", "height")).toBe(value(".cardFoot", "line-height"));
    expect(value(".cardLoaders", "flex-wrap")).toBe("wrap");
    expect(value(".cardLoaders", "overflow")).toBe("hidden");
    expect(value(".loadersShort", "width")).toBe("0");
    expect(value(".loadersShort", "flex")).toBe("1 0 0");
    expect(value(".loadersFull", "flex")).toBe("none");
  });
});

describe("结果卡色带上的标签", () => {
  it("不分有没有预览图都垫表面色：没有图时底纹花瓣不从对勾与类型名后面透出来", () => {
    expect(css).toMatch(/\n\.band :is\(\.kindTag, \.installedTag\) > \[data-tone\]\s*\{\s*background-color: var\(--sk-surface\);\s*\}/);
  });
});

describe("说明行与工具条不被晚到的文字挤动", () => {
  it("「清除筛选」固定在行尾（计数槽的宽度由 LabelSlot 的候选撑出，见页面测试）", () => {
    expect(value(".infoCount", "display")).toBe("inline-block");
    expect(value(".infoClear", "margin-left")).toBe("auto");
  });

  it("适配实例下拉定宽：实例列表晚到、有实例装好变就绪时，触发器不随最长的实例名在一个范围里伸缩", () => {
    expect(value(".fitSelect", "width")).toBe("184px");
    // 下限为 0：一行放不下时收窄多少只看窗口宽度，不被实例名撑住
    expect(value(".fitSelect", "min-width")).toBe("0");
    expect(declarations(".fitSelect").has("max-width")).toBe(false);
  });

  it("工具条始终一行：放不下时只有适配下拉变窄，标签、筛选与排序不缩", () => {
    expect(declarations(".toolbar").has("flex-wrap")).toBe(false);
    expect(declarations(".toolbarRight").has("flex-wrap")).toBe(false);
    expect(value(".toolbarRight", "min-width")).toBe("0");
    expect([".kindTabs", ".filterButton", ".sortSelect"].map((s) => value(s, "flex"))).toEqual(["none", "none", "none"]);
  });

  it("筛选条件数角标绝对定位叠在按钮角上，不占按钮宽度", () => {
    expect(value(".filterBadge", "position")).toBe("absolute");
  });

  it("筛选浮层按内容取宽、不定宽：加载器一行五项分段比 320 宽也排得下；下限仍是 320（主体 318 加两侧 1px 描边）", () => {
    expect(value(".filterPanel", "width")).toBe("max-content");
    expect(declarations(".filterPanel").has("max-width")).toBe(false);
    expect(value(".filterBody", "box-sizing")).toBe("border-box");
    expect(value(".filterBody", "min-width")).toBe("318px");
  });

  it("角标的描边随工具条吸住与否取工具条此刻的底色：伸出按钮的那半圈落在底色上，不多出一圈异色的环", () => {
    expect(value(".toolbarWrap", "--badge-ring")).toBe("var(--sk-bg)");
    expect(value(".toolbarWrap", "--badge-ring")).toBe(value(".toolbarWrap", "background"));
    expect(value(".toolbarWrap[data-stuck]", "--badge-ring")).toBe("var(--sk-surface)");
    expect(value(".toolbarWrap[data-stuck]", "--badge-ring")).toBe(value(".toolbarWrap[data-stuck]", "background"));
  });

  it("热门分类的对勾位常驻：没选中时只是透明，选中时显出", () => {
    expect(value(".chip [data-glyph]", "opacity")).toBe("0");
    expect(value('.chip[aria-pressed="true"] [data-glyph]', "opacity")).toBe("1");
    // 显隐不改宽度：没有用 display 或尺寸去藏
    expect(declarations(".chip [data-glyph]").has("display")).toBe(false);
    expect(declarations(".chip [data-glyph]").has("width")).toBe(false);
  });
});

describe("吸顶工具条只动底色与透明度", () => {
  it("阴影画在 ::after 叠层上淡入淡出，吸住与松开都不过渡 box-shadow 本身", () => {
    expect(declarations(".toolbarWrap[data-stuck]").has("box-shadow")).toBe(false);
    expect(value(".toolbarWrap::after", "box-shadow")).toBe("var(--sk-shadow-sm)");
    expect(value(".toolbarWrap::after", "opacity")).toBe("0");
    expect(value(".toolbarWrap[data-stuck]::after", "opacity")).toBe("1");
    expect(value(".toolbarWrap::after", "transition")).toBe("opacity var(--sk-dur-hover) var(--sk-ease)");
    expect(value(".toolbarWrap", "transition")).toBe("background-color var(--sk-dur-hover) var(--sk-ease)");
  });

  it("样式表里没有对布局与阴影属性的过渡", () => {
    for (const rule of css.matchAll(/transition\s*:([^;}]*)/g)) {
      expect(rule[1]).not.toMatch(/\b(all|width|height|top|left|margin|padding|box-shadow|filter)\b/);
    }
  });
});

// 文字色按对比度分档：普通 accent 落到 accent-soft 一类底上不到 4.5:1，强调色文字只用 accent-strong；
// text-3 在日樱底上约 2.1:1，只能画装饰，要读到的说明用 text-2。
describe("文字颜色", () => {
  it("眉题是强调色文字，用 accent-strong", () => {
    expect(value(".eyebrow", "color")).toBe("var(--sk-accent-strong)");
  });

  it("热门分类说明、作者行、卡片底栏与列表尾说明都是要读到的信息，用 text-2", () => {
    for (const selector of [".chipsLabel", ".cardAuthor", ".cardFoot", ".listNote"]) {
      expect([selector, value(selector, "color")]).toEqual([selector, "var(--sk-text-2)"]);
    }
  });

  it("text-3 只留给说明行里装饰性的「·」分隔", () => {
    const users = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter((rule) => rule[2].includes("var(--sk-text-3)")).map((rule) => rule[1].trim());
    expect(users).toEqual([".infoPart:not(:first-child)::before"]);
  });
});
