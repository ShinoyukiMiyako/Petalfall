// 主页骨架与真实内容同尺寸：骨架的数值尺寸（SKELETON_SIZE）与骨架行的样式，必须和它们模仿的那个组件取同一个值。
// jsdom 不做布局，这里直接读令牌与样式表核对；哪边改了另一边没跟上，加载完就会跳。
// 另核对几条只能在样式表里看到的动效约定：近 7 天花期的选中环与入场、卡槽实心卡的圆角裁切与纵向刻度轨、卡面换形态时字色过渡、悬停只抬人物。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { SKELETON_SIZE } from "./layout";
import { WEEK_BLOOM_HEIGHT } from "./PlayCards";

const strip = (source: string) => source.replace(/\/\*[\s\S]*?\*\//g, "");
const read = (path: string) => strip(readFileSync(new URL(path, import.meta.url), "utf8"));

const home = read("./home.module.css");
const tokens = read("../../styles/tokens.css");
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
    expect(declaration(block(home, ':global(:root[data-sk-tier="wide"]) .heroName'), "line-height")).toBe("var(--sk-lh-display)");
  });

  it("标签、顶行定高与右上角卡包序号骨架的高对齐组件尺寸", () => {
    expect(SKELETON_SIZE.tagSm).toBe(customPx(block(tag, '.tag[data-size="sm"]'), "--tag-height"));
    expect(SKELETON_SIZE.buttonSm).toBe(customPx(block(button, '.button[data-size="sm"]'), "--button-height"));
    expect(customPx(block(home, ".home"), "--home-hero-top")).toBe(SKELETON_SIZE.buttonSm);
    expect(declaration(block(home, ".heroTop"), "min-height")).toBe("var(--home-hero-top)");
    // 序号标签靠 margin-left: auto 贴在顶行右端，不再给浮在框体上的胶囊条留右内边距
    expect(declaration(block(home, ".deckBadge"), "margin-left")).toBe("auto");
    expect(declaration(block(home, ".deckBadge"), "font-variant-numeric")).toBe("tabular-nums");
    expect(home).not.toMatch(/--home-deck-room|heroDeckBar/);
  });
});

describe("样式表里的动效约定", () => {
  it("卡槽与实心卡：外框铺微凹底衬并裁切，每张卡自带不透明表面色、圆角描边与独立封面裁切层，全页不用背景模糊", () => {
    expect(declaration(block(home, ".rowOne.slotStage"), "background")).toBe("var(--sk-bg-2)");
    const frame = block(home, ".heroFrame");
    expect(declaration(frame, "isolation")).toBe("isolate");
    expect(declaration(frame, "overflow")).toBe("hidden");
    expect(declaration(frame, "border-radius")).toBe("calc(var(--sk-r-lg) - 1px)");

    const card = block(home, ".slotCard");
    expect(declaration(card, "background")).toBe("var(--sk-surface)");
    expect(declaration(card, "border-radius")).toBe("calc(var(--sk-r-lg) - 1px)");
    expect(declaration(card, "outline")).toBe("1px solid var(--sk-line)");
    expect(declaration(card, "box-shadow")).toBe("var(--sk-shadow-sm)");
    expect(declaration(card, "position")).toBe("absolute");
    expect(declaration(card, "inset")).toBe("0");

    const flow = block(home, '.slotCard[data-flow="true"]');
    expect(declaration(flow, "position")).toBe("relative");
    expect(declaration(flow, "flex")).toBe("1");

    const resident = block(home, '.slotCard[data-role="resident"]');
    expect(declaration(resident, "pointer-events")).toBe("none");
    expect(declaration(resident, "box-shadow")).toBe("none");
    expect(home).toContain('.heroFrame:has(.slotCard[data-role="front"] .heroCover:is([data-source="texture"], [data-source="remote"])) .slotDot:not([data-active="true"])');
    expect(home).not.toContain(".heroFrame:has(.heroCover:");

    const clip = block(home, ".slotClip");
    expect(declaration(clip, "overflow")).toBe("hidden");
    expect(declaration(clip, "border-radius")).toBe("calc(var(--sk-r-lg) - 1px)");
    const cover = block(home, ".slotClip > .heroCover");
    expect(declaration(cover, "position")).toBe("absolute");
    expect(declaration(cover, "inset")).toBe("0");
    expect(declaration(block(home, ".slotScrim"), "background")).toBe("var(--sk-scrim)");
    expect(home).not.toMatch(/backdrop-filter|previewBar/);
  });

  it("卡槽右侧纵向刻度轨：激活刻度按 settle 弹簧伸长并换强调色；右侧方块只定位不接动画", () => {
    const dot = block(home, ".slotDot");
    expect(declaration(dot, "width")).toBe("var(--sk-space-4)");
    expect(declaration(dot, "height")).toBe("var(--sk-space-4)");
    expect(declaration(dot, "transition")).toMatch(/height var\(--sk-spring-settle-dur\) var\(--sk-spring-settle\)/);
    const active = block(home, '.slotDot[data-active="true"]');
    expect(declaration(active, "height")).toBe("var(--sk-space-14)");
    expect(declaration(active, "background")).toBe("var(--sk-accent)");
    expect(declaration(block(home, ".heroBlock"), "transform")).toBe("translateY(-50%)");
  });

  it("近 7 天花期的日位：悬停换底色有过渡，按下缩一点，减少动画时不缩只降透明度", () => {
    expect(declaration(block(home, "button.weekDay"), "transition")).toMatch(/background-color var\(--sk-dur-hover\)/);
    expect(declaration(block(home, "button.weekDay:not(:disabled):active"), "scale")).toBe("0.97");
    const reduced = block(home, ":global([data-sk-reduced]) button.weekDay:not(:disabled):active");
    expect(declaration(reduced, "scale")).toBe("none");
    expect(declaration(reduced, "opacity")).toBe("0.85");
  });

  it("近 7 天花期的选中环画在日位常驻的 ::before 叠层上、只过渡透明度；键盘焦点环顶替它", () => {
    const picked = [...home.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((m) => m[1].includes("[data-picked]"));
    expect(picked.map((m) => m[1].trim()).sort()).toEqual([".weekDay[data-picked] .weekValue", ".weekDay:not([data-picked]) .weekValue", ".weekDay[data-picked]::before", ".weekDay[data-picked]:focus-visible::before"].sort());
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

  it("近 7 天花期整行固定高，日位的内容放得下：上下内边距、时长一行、图形区（格宽 2 时高 20）、两道间距与星期一行", () => {
    expect(declaration(block(home, ".weekBloom"), "height")).toBe("var(--home-week-height)");
    expect(declaration(block(home, ".weekBloom"), "align-content")).toBe("end");
    const row = customPx(block(home, ".home"), "--home-week-height");
    const day = block(home, ".weekDay");
    expect(declaration(day, "padding")).toBe("var(--sk-space-6) 0 var(--sk-space-4)");
    expect(declaration(day, "gap")).toBe("var(--sk-space-4)");
    const value = block(home, ".weekValue");
    expect(declaration(value, "height")).toBe("var(--sk-lh-micro)");
    expect(declaration(value, "line-height")).toBe("var(--sk-lh-micro)");
    expect(declaration(value, "flex")).toBe("none");
    expect(declaration(block(home, ".weekLabel"), "line-height")).toBe("var(--sk-lh-caption)");
    expect(WEEK_BLOOM_HEIGHT).toBe(20);
    const content =
      tokenPx("--sk-space-6") +
      tokenPx("--sk-lh-micro") +
      tokenPx("--sk-space-4") +
      WEEK_BLOOM_HEIGHT +
      tokenPx("--sk-space-4") +
      tokenPx("--sk-lh-caption") +
      tokenPx("--sk-space-4");
    expect(content).toBe(70);
    expect(row).toBe(72);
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
    expect(() => block(home, ".weekDay[data-today] .weekValue")).toThrow();
  });

  /** 问候卡统计区窄于 width 时生效的那一组规则。 */
  const narrower = (width: number): string => {
    const query = [...home.matchAll(/@container \(width < (\d+)px\) \{((?:[^{}]*\{[^{}]*\})*)\s*\}/g)].find((m) => Number(m[1]) === width);
    if (query === undefined) throw new Error(`样式表里没有问候卡统计区窄于 ${width}px 的容器查询`);
    return query[2];
  };
  /** 七个日位各宽 day 时统计区的宽。 */
  const careerAt = (day: number) => day * 7 + tokenPx("--sk-space-4") * 6;

  it("近 7 天花期的日位窄于 34px 时，星期从全写换成一个字的写法；平时只露出全写", () => {
    expect(declaration(block(home, ".fitShort"), "display")).toBe("none");
    const narrow = narrower(careerAt(34));
    expect(declaration(block(narrow, ".weekLabel .fitFull"), "display")).toBe("none");
    expect(declaration(block(narrow, ".weekLabel .fitShort"), "display")).toBe("inline");
  });

  it("近 7 天花期的日位窄于 28px 时只写选中那天的时长；间距并进日位，选中环从时长下面起、向内画", () => {
    expect(declaration(block(home, ".greetCareer"), "container-type")).toBe("inline-size");
    const narrow = narrower(careerAt(28));
    expect(declaration(block(narrow, ".weekDay:not([data-picked]) .weekValue"), "opacity")).toBe("0");
    expect(declaration(block(narrow, ".weekBloom"), "gap")).toBe("0");
    const ring = block(narrow, ".weekDay::before");
    expect(declaration(ring, "inset")).toBe("calc(var(--sk-space-6) + var(--sk-lh-micro)) 0 0");
    expect(declaration(ring, "box-shadow")).toBe("var(--home-picked-ring-inner)");
    expect(declaration(block(home, ".home"), "--home-picked-ring-inner")).toBe("inset 0 0 0 2px var(--sk-accent-strong)");
    // 花（18 宽）比环内宽，要排在环的上层
    expect(declaration(block(narrow, ".weekSlot"), "position")).toBe("relative");
  });

  it("问候卡第二格：统计区窄于 192px 时今日时长换短写，窄于 168px 时说明也换；比一半宽的内容把这一格撑宽，不省略", () => {
    for (const [width, scope] of [
      [192, ".greetStatValue"],
      [168, ".greetStat .ellipsis"],
    ] as const) {
      const narrow = narrower(width);
      expect(declaration(block(narrow, `${scope} .fitFull`), "display")).toBe("none");
      expect(declaration(block(narrow, `${scope} .fitShort`), "display")).toBe("inline");
    }
    expect(declaration(block(home, ".greetStats"), "grid-template-columns")).toBe("minmax(0, 1fr) minmax(min-content, 1fr)");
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

  it("大卡慢提示绝对定位在骨架顶行标签与切卡胶囊之间那一格：不占流内高度，出现时标题区与胶囊不被往上顶", () => {
    const hint = block(home, ".heroSlowHint");
    expect(declaration(hint, "position")).toBe("absolute");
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
    expect(block(home, ".greetTitle")).not.toMatch(/gap/);
  });

  it("立绘悬停只抬人物，花瓣地面与按钮本身不动", () => {
    expect(declaration(block(home, ":global(:root:not([data-sk-reduced])) .figureButton:hover .figure"), "translate")).toBe("0 calc(var(--sk-space-4) * -1)");
    expect(() => block(home, ":global(:root:not([data-sk-reduced])) .figureButton:hover")).toThrow();
    expect(block(home, ".figureButton")).not.toMatch(/translate/);
  });
});
