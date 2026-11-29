// 主页骨架与真实内容同尺寸：骨架的数值尺寸（SKELETON_SIZE）与骨架行的样式，必须和它们模仿的那个组件取同一个值。
// jsdom 不做布局，这里直接读令牌与样式表核对；哪边改了另一边没跟上，加载完就会跳。
// 另核对几条只能在样式表里看到的动效约定：近 7 天花期的选中环与入场、卡面换形态时字色过渡、悬停只抬人物。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { SKELETON_SIZE } from "./layout";

const strip = (source: string) => source.replace(/\/\*[\s\S]*?\*\//g, "");
const read = (path: string) => strip(readFileSync(new URL(path, import.meta.url), "utf8"));

const home = read("./home.module.css");
const tokens = read("../../styles/tokens.css");
const statTile = read("../../ui/StatTile.module.css");
const tag = read("../../ui/Tag.module.css");
const button = read("../../ui/Button.module.css");

/** 令牌的像素值（取第一处定义：字阶不随主题变）。 */
function tokenPx(name: string): number {
  const m = new RegExp(`${name}\\s*:\\s*(\\d+(?:\\.\\d+)?)px`).exec(tokens);
  if (m === null) throw new Error(`令牌 ${name} 没有像素值`);
  return Number(m[1]);
}

/** 选择器恰好是 selector 的那一条规则的声明块；同一选择器写了几条时拼在一起。 */
function block(source: string, selector: string): string {
  const bodies: string[] = [];
  for (const rule of source.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
    const selectors = rule[1].split(",").map((part) => part.trim());
    if (selectors.includes(selector)) bodies.push(rule[2]);
  }
  if (bodies.length === 0) throw new Error(`样式表里没有 ${selector}`);
  return bodies.join(";");
}

function declaration(body: string, property: string): string {
  const m = new RegExp(`(?:^|;|\\s)${property}\\s*:\\s*([^;]+)`).exec(body);
  if (m === null) throw new Error(`没有声明 ${property}`);
  return m[1].trim();
}

/** 自定义属性的像素值：`--name: 18px`。 */
function customPx(body: string, name: string): number {
  const m = new RegExp(`${name}\\s*:\\s*(\\d+)px`).exec(body);
  if (m === null) throw new Error(`没有声明 ${name}`);
  return Number(m[1]);
}

describe("骨架尺寸与真实内容取同一个值", () => {
  it("名字骨架是对应字阶的行高：问候卡 title、大卡 hero、wide 档大卡 display", () => {
    expect(SKELETON_SIZE.greetName).toBe(tokenPx("--sk-lh-title"));
    expect(SKELETON_SIZE.heroName).toBe(tokenPx("--sk-lh-hero"));
    expect(SKELETON_SIZE.heroNameWide).toBe(tokenPx("--sk-lh-display"));
    // 大卡名称在 wide 档确实换成 display 字阶
    expect(declaration(block(home, ':global(:root[data-sk-tier="wide"]) .heroName'), "line-height")).toBe("var(--sk-lh-display)");
  });

  it("标签与小按钮骨架的高是组件自己的高", () => {
    expect(SKELETON_SIZE.tagSm).toBe(customPx(block(tag, '.tag[data-size="sm"]'), "--tag-height"));
    expect(SKELETON_SIZE.buttonSm).toBe(customPx(block(button, '.button[data-size="sm"]'), "--button-height"));
  });

  it("数据块骨架的数值行与 StatTile 数值行同高，骨架条比行矮", () => {
    const value = block(statTile, ".value");
    expect(declaration(value, "font-size")).toBe("var(--sk-fs-title)");
    const ratio = Number(declaration(value, "line-height"));
    expect(declaration(block(home, ".statSkeletonValue"), "height")).toBe(`calc(var(--sk-fs-title) * ${ratio})`);
    expect(SKELETON_SIZE.statValue).toBeLessThanOrEqual(tokenPx("--sk-fs-title") * ratio);
  });

  it("数据块骨架的标签与环比行是 caption 行高，与 StatTile 的标签、环比一致", () => {
    expect(declaration(block(home, ".statSkeleton"), "line-height")).toBe("var(--sk-lh-caption)");
    expect(declaration(block(statTile, ".label"), "line-height")).toBe("var(--sk-lh-caption)");
    expect(declaration(block(statTile, ".delta"), "line-height")).toBe("var(--sk-lh-caption)");
    // 三行之间的间距同 StatTile
    expect(declaration(block(home, ".statSkeleton"), "gap")).toBe(declaration(block(statTile, ".tile"), "gap"));
  });
});

describe("样式表里的动效约定", () => {
  it("近 7 天花期的日位：悬停换底色有过渡，按下缩一点，减少动画时不缩只降透明度", () => {
    expect(declaration(block(home, "button.weekDay"), "transition")).toMatch(/background-color var\(--sk-dur-hover\)/);
    expect(declaration(block(home, "button.weekDay:not(:disabled):active"), "scale")).toBe("0.97");
    const reduced = block(home, ":global([data-sk-reduced]) button.weekDay:not(:disabled):active");
    expect(declaration(reduced, "scale")).toBe("none");
    expect(declaration(reduced, "opacity")).toBe("0.85");
  });

  it("近 7 天花期的选中环画在日位常驻的 ::before 叠层上、只过渡透明度；键盘焦点环顶替它", () => {
    // 环只写在常驻叠层的基础规则里：带选中标记的规则（叠层上的与时长一行的）只换透明度与字色，一条都不碰 box-shadow、outline、border，
    // 选中切换不增删阴影，也不和焦点环争日位自己的 box-shadow
    const picked = [...home.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((m) => m[1].includes("[data-picked]"));
    expect(picked.map((m) => m[1].trim()).sort()).toEqual([".weekDay[data-picked] .weekValue", ".weekDay[data-picked]::before", ".weekDay[data-picked]:focus-visible::before"].sort());
    for (const [, , body] of picked) expect(body).not.toMatch(/box-shadow|outline|border/);

    const ring = block(home, ".weekDay::before");
    expect(declaration(ring, "position")).toBe("absolute");
    expect(declaration(ring, "inset")).toBe("0");
    expect(declaration(ring, "border-radius")).toBe("inherit");
    expect(declaration(ring, "box-shadow")).toBe("var(--home-picked-ring)");
    expect(declaration(ring, "opacity")).toBe("0");
    expect(declaration(ring, "pointer-events")).toBe("none");
    expect(declaration(ring, "transition")).toBe("opacity var(--sk-dur-hover) var(--sk-ease)");
    expect(declaration(block(home, ".weekDay[data-picked]::before"), "opacity")).toBe("1");
    expect(declaration(block(home, ".weekDay[data-picked]:focus-visible::before"), "opacity")).toBe("0");
    // 环外扩的宽度正好是日位之间的间距：2px 表面色加 2px 强调色，压不到相邻日位
    expect(declaration(block(home, ".home"), "--home-picked-ring")).toBe("0 0 0 2px var(--sk-surface), 0 0 0 4px var(--sk-accent-strong)");
    expect(declaration(block(home, ".weekBloom"), "gap")).toBe("var(--sk-space-4)");
  });

  it("近 7 天花期的今天只换字色与字重，不铺底色", () => {
    const today = block(home, ".weekDay[data-today] .weekLabel");
    expect(declaration(today, "color")).toBe("var(--sk-accent-strong)");
    expect(declaration(today, "font-weight")).toBe("var(--sk-w-title)");
    const rules = [...home.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((m) => m[1].includes("[data-today]") && m[1].includes("week"));
    expect(rules.length).toBeGreaterThan(0);
    for (const [, , body] of rules) expect(body).not.toMatch(/background/);
  });

  it("近 7 天花期数据到了才换上的花：入场只动透明度与缩放，从底边长出来；减少动画时只淡入", () => {
    const late = declaration(block(home, ".weekArt[data-late]"), "animation");
    expect(late).toMatch(/^weekBloomIn var\(--sk-dur-in\) var\(--sk-ease-out\),\s*weekBloomGrow var\(--sk-spring-pop-dur\) var\(--sk-spring-pop\)$/);
    expect(declaration(block(home, ":global([data-sk-reduced]) .weekArt[data-late]"), "animation")).toBe("weekBloomIn var(--sk-dur-in) var(--sk-ease-out)");
    expect(block(home, "@keyframes weekBloomIn").replace(/\s+/g, " ").trim()).toBe("from { opacity: 0;");
    expect(block(home, "@keyframes weekBloomGrow").replace(/\s+/g, " ").trim()).toBe("from { scale: 0.6;");
    expect(declaration(block(home, ".weekArt"), "transform-origin")).toBe("50% 100%");
  });

  it("近 7 天花期整行固定高，日位的内容放得下：上下内边距、时长一行、图形区（最高一档 30）、两道间距与星期一行", () => {
    expect(declaration(block(home, ".weekBloom"), "height")).toBe("var(--home-week-height)");
    expect(declaration(block(home, ".weekBloom"), "align-content")).toBe("end");
    const row = customPx(block(home, ".home"), "--home-week-height");
    const day = block(home, ".weekDay");
    expect(declaration(day, "padding")).toBe("var(--sk-space-6) 0 var(--sk-space-4)");
    expect(declaration(day, "gap")).toBe("var(--sk-space-4)");
    // 时长一行的高写死、不随有没有字变：空着的日位与写了时长的日位同高，加载前后也同高
    const value = block(home, ".weekValue");
    expect(declaration(value, "height")).toBe("var(--sk-lh-micro)");
    expect(declaration(value, "line-height")).toBe("var(--sk-lh-micro)");
    expect(declaration(value, "flex")).toBe("none");
    expect(declaration(block(home, ".weekLabel"), "line-height")).toBe("var(--sk-lh-caption)");
    const content =
      tokenPx("--sk-space-6") + tokenPx("--sk-lh-micro") + tokenPx("--sk-space-4") + 30 + tokenPx("--sk-space-4") + tokenPx("--sk-lh-caption") + tokenPx("--sk-space-4");
    expect(content).toBe(80);
    expect(row).toBe(106);
    expect(content).toBeLessThanOrEqual(row);
  });

  it("近 7 天花期的时长一行：小号字阶、次级字色、等宽数字不换行；空着时透明，数据到了按淡入时长过渡；选中的那天换强调色", () => {
    const value = block(home, ".weekValue");
    expect(declaration(value, "font-size")).toBe("var(--sk-fs-micro)");
    expect(declaration(value, "font-weight")).toBe("var(--sk-w-medium)");
    expect(declaration(value, "color")).toBe("var(--sk-text-2)");
    expect(declaration(value, "font-variant-numeric")).toBe("tabular-nums");
    expect(declaration(value, "white-space")).toBe("nowrap");
    expect(declaration(value, "transition")).toBe("opacity var(--sk-dur-in) var(--sk-ease-out)");
    expect(declaration(block(home, ".weekValue[data-empty]"), "opacity")).toBe("0");
    const picked = block(home, ".weekDay[data-picked] .weekValue");
    expect(declaration(picked, "color")).toBe("var(--sk-accent-strong)");
    expect(declaration(picked, "font-weight")).toBe("var(--sk-w-title)");
    // 今天那一位的时长与别的日子同色：今天只靠星期一格的字色与字重标出
    expect(() => block(home, ".weekDay[data-today] .weekValue")).toThrow();
  });

  it("大卡卡面换成平铺或图片时，名称、时间与信息行的字色随底图过渡", () => {
    for (const cls of [".heroName", ".heroWhen", ".heroLine"]) {
      expect(declaration(block(home, cls), "transition")).toBe("color var(--sk-dur-in) var(--sk-ease-out)");
    }
  });

  it("大卡的骨架层与内容层都撑满卡片：纵向 flex 且占满余高，标题区与胶囊才能和内容一样压在底边", () => {
    for (const selector of ['.heroLoadable > [aria-hidden="true"]', ".heroLoaded"]) {
      const body = block(home, selector);
      expect(declaration(body, "display")).toBe("flex");
      expect(declaration(body, "flex")).toBe("1");
      expect(declaration(body, "flex-direction")).toBe("column");
    }
  });

  it("大卡慢提示绝对定位在骨架顶行标签与按钮之间那一格：不占流内高度，出现时标题区与胶囊不被往上顶", () => {
    const hint = block(home, ".heroSlowHint");
    expect(declaration(hint, "position")).toBe("absolute");
    // 上沿与左右的内边距取大卡内容区自己的，标签、按钮两侧的间距取顶行的 gap
    const [padTop, padSide] = declaration(block(home, ".heroInner"), "padding").split(" ");
    const gap = declaration(block(home, ".heroTop"), "gap");
    expect(declaration(hint, "top")).toBe(padTop);
    expect(declaration(hint, "left")).toBe(`calc(${padSide} + var(--hero-hint-start) + ${gap})`);
    expect(declaration(hint, "right")).toBe(`calc(${padSide} + var(--hero-hint-end) + ${gap})`);
    expect(declaration(hint, "height")).toBe("var(--hero-hint-height)");
  });

  it("问候卡名字一行与上下的间距是内边距：外边距会穿过加载区与出没动画的层折叠，退场层抽成绝对定位时错开", () => {
    const name = block(home, ".greetName");
    expect(name).not.toMatch(/margin/);
    expect(declaration(name, "display")).toBe("block");
    expect(declaration(name, "padding")).toBe("var(--sk-space-2) 0 var(--sk-space-4)");
    expect(declaration(name, "line-height")).toBe("var(--sk-lh-title)");
    // 原先这 2 px 是标题的行距：挪进名字一行之后标题自己不再有间距，没有账户时问候下面不多出空白
    expect(block(home, ".greetTitle")).not.toMatch(/gap/);
  });

  it("立绘悬停只抬人物，花瓣地面与按钮本身不动", () => {
    expect(declaration(block(home, ":global(:root:not([data-sk-reduced])) .figureButton:hover .figure"), "translate")).toBe("0 calc(var(--sk-space-4) * -1)");
    expect(() => block(home, ":global(:root:not([data-sk-reduced])) .figureButton:hover")).toThrow();
    expect(block(home, ".figureButton")).not.toMatch(/translate/);
  });
});
