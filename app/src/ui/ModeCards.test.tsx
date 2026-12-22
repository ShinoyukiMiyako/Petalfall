// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas, type CanvasStub } from "../art/illustrations/test-canvas";
import { ACCENT_NAMES, APPEARANCE_MODES, type AccentName, type AppearanceMode } from "../domain/types";
import { keydown, render, stubMatchMedia, type Rendered } from "../test/dom";
import { MODE_ICON, ModeCards, type ModeOption, type PreviewAccent, type PreviewMode } from "./ModeCards";

let view: Rendered | undefined;
let canvases: CanvasStub;

// 预览里的花枝是按设备像素现画的位图：jsdom 没有 2D 上下文与离屏画布，也没有 matchMedia
beforeEach(() => {
  stubMatchMedia(false);
  canvases = stubCanvas();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

const OPTIONS: readonly ModeOption[] = [
  { value: "day", label: "日樱", desc: "浅粉白底，适合白天" },
  { value: "night", label: "夜樱", desc: "深紫灰底与紫水晶点缀" },
];

const SYSTEM_OPTION: ModeOption = { value: "system", label: "跟随系统", desc: "随 Windows 的明暗切换" };

/** 有自己一套预览令牌的明暗；跟随系统借这两套左右并排画。 */
const PAINTED_MODES = ["day", "night"] as const;

/** 受控用法：回报的取值写回 value，与页面里的用法一致。 */
function Controlled({ initial, accent, onChange }: { initial: PreviewMode; accent: PreviewAccent; onChange: (mode: PreviewMode) => void }) {
  const [value, setValue] = useState(initial);
  return (
    <ModeCards
      value={value}
      accent={accent}
      options={OPTIONS}
      onChange={(mode) => {
        onChange(mode);
        setValue(mode);
      }}
      ariaLabel="明暗"
    />
  );
}

function mount(value: PreviewMode, accent: PreviewAccent, onChange = vi.fn()) {
  view = render(<Controlled initial={value} accent={accent} onChange={onChange} />);
  return onChange;
}

const radios = () => [...document.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
const minis = () => radios().map((r) => r.querySelector<HTMLElement>("[data-mode]") as HTMLElement);

/** 一幅预览的组成：花枝插画框（取 canvas 的外框）、文字线、强调色胶囊，外加直接子元素的个数。 */
function partsOf(mini: HTMLElement) {
  const canvas = mini.querySelector("canvas");
  if (canvas === null) throw new Error(`${mini.dataset.mode} 预览里没有花枝`);
  const frame = canvas.parentElement as HTMLElement;
  return {
    frame,
    lines: mini.querySelectorAll("i").length,
    pills: [...mini.querySelectorAll<HTMLElement>("b")].map((b) => b.hasAttribute("data-accent")),
    children: mini.children.length,
  };
}

// jsdom 环境里的 URL 是 jsdom 自己的实现，node:fs 不认，按文件路径读
const HERE = dirname(fileURLToPath(import.meta.url));
const css = readFileSync(join(HERE, "./ModeCards.module.css"), "utf8");
const tokens = readFileSync(join(HERE, "../styles/tokens.css"), "utf8");

const plain = css.replace(/\/\*[\s\S]*?\*\//g, "");

/** 选择器恰好为 selector 的那条规则的声明体（不含注释）。 */
function ruleOf(selector: string): string {
  const at = plain.indexOf(`\n${selector} {`);
  if (at < 0) throw new Error(`样式里缺少 ${selector}`);
  return plain.slice(at + selector.length + 3, plain.indexOf("}", at));
}

/** 选择器块里某个私有变量引用的令牌名。 */
function varIn(selector: string, name: string): string {
  const at = css.indexOf(`${selector} {`);
  if (at < 0) throw new Error(`样式里缺少 ${selector}`);
  const body = css.slice(at, css.indexOf("}", at));
  const m = new RegExp(`${name}:\\s*var\\((--sk-[a-z0-9-]+)\\)`).exec(body);
  if (m === null) throw new Error(`${selector} 没有声明 ${name}`);
  return m[1];
}

describe("取值与领域模型同形", () => {
  it("明暗与强调色的取值集合与领域模型一致，可以互相赋值", () => {
    const modes: readonly PreviewMode[] = APPEARANCE_MODES;
    const accents: readonly PreviewAccent[] = ACCENT_NAMES;
    const backMode: AppearanceMode = "night" satisfies PreviewMode;
    const backAccent: AccentName = "moss" satisfies PreviewAccent;
    expect([...modes]).toEqual(["day", "night", "system"]);
    expect([...accents]).toEqual(["sakura", "amethyst", "moss"]);
    expect([backMode, backAccent]).toEqual(["night", "moss"]);
    expect(MODE_ICON).toEqual({ day: "sun", night: "moon", system: "monitor" });
  });
});

describe("ModeCards", () => {
  it("两张卡各画自己明暗的一小幅：镜像的花枝、两条文字线、一枚强调色胶囊，强调色跟随传入的强调色", () => {
    mount("day", "amethyst");
    expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    expect(minis().map((m) => [m.dataset.mode, m.dataset.tint])).toEqual([
      ["day", "amethyst"],
      ["night", "amethyst"],
    ]);
    for (const mini of minis()) {
      expect(mini.getAttribute("aria-hidden")).toBe("true");
      expect(mini.parentElement).toBe(mini.closest('[role="radio"]'));
      const { frame, lines, pills, children } = partsOf(mini);
      expect([frame.parentElement, frame.dataset.mirror, frame.style.width, frame.style.height]).toEqual([mini, "true", "108px", "72px"]);
      expect([lines, pills, children]).toEqual([2, [true], 2]);
    }
  });

  it("花枝固定一档尺寸：两幅贴的是同一张位图，只画一次", () => {
    mount("night", "sakura");
    expect(canvases.draws).toHaveLength(2);
    expect(canvases.draws.map((draw) => draw.canvas)).toEqual(minis().map((mini) => mini.querySelector("canvas")));
    expect(new Set(canvases.draws.map((draw) => draw.source)).size).toBe(1);
  });

  it("换强调色后两幅预览的强调色标记跟着换，胶囊取到该明暗下这一强调色的预览令牌", () => {
    const pillToken = (mini: HTMLElement) => {
      if (mini.querySelector("b[data-accent]") === null) throw new Error("预览里没有强调色胶囊");
      return varIn(`.mini[data-mode="${mini.dataset.mode}"][data-tint="${mini.dataset.tint}"]`, "--mini-accent");
    };
    mount("day", "amethyst");
    expect(minis().map(pillToken)).toEqual(["--sk-preview-day-amethyst", "--sk-preview-night-amethyst"]);
    view?.rerender(<Controlled initial="day" accent="moss" onChange={vi.fn()} />);
    expect(minis().map((m) => m.dataset.tint)).toEqual(["moss", "moss"]);
    expect(minis().map(pillToken)).toEqual(["--sk-preview-day-moss", "--sk-preview-night-moss"]);
  });

  it("不在子树上重设外观属性，也不写任何主题令牌", () => {
    mount("night", "moss");
    const root = view?.container as HTMLElement;
    expect(root.querySelectorAll("[data-sk-mode], [data-sk-accent]")).toHaveLength(0);
    for (const el of root.querySelectorAll<HTMLElement>("*")) expect(el.getAttribute("style") ?? "").not.toMatch(/--sk-/);
  });

  it("点未选中的卡切换并回报取值；点已选中的卡不回报", () => {
    const onChange = mount("day", "sakura");
    act(() => radios()[0].click());
    expect(onChange).not.toHaveBeenCalled();
    act(() => radios()[1].click());
    expect(onChange.mock.calls).toEqual([["night"]]);
    expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual(["false", "true"]);
  });

  it("组内只有已选项可 Tab 停靠；方向键移动焦点并立即选中，首尾循环", () => {
    const onChange = mount("night", "sakura");
    expect(radios().map((r) => r.tabIndex)).toEqual([-1, 0]);
    act(() => radios()[1].focus());
    keydown(radios()[1], "ArrowRight");
    expect(document.activeElement).toBe(radios()[0]);
    keydown(radios()[0], "ArrowLeft");
    expect(document.activeElement).toBe(radios()[1]);
    expect(onChange.mock.calls).toEqual([["day"], ["night"]]);
  });

  it("单选组以传入的名称命名；每张卡的可访问名称含名称与说明", () => {
    mount("day", "sakura");
    expect(document.querySelector('[role="radiogroup"]')?.getAttribute("aria-label")).toBe("明暗");
    expect(radios().map((r) => r.textContent)).toEqual(["日樱浅粉白底，适合白天", "夜樱深紫灰底与紫水晶点缀"]);
  });

  it("跟随系统那张卡左日樱、右夜樱两半并排，每半各带花枝与强调色胶囊，强调色同样跟随传入的；三张卡排成一组单选", () => {
    const onChange = vi.fn();
    view = render(<ModeCards value="system" accent="moss" options={[...OPTIONS, SYSTEM_OPTION]} onChange={onChange} ariaLabel="明暗" />);
    expect(radios().map((r) => r.getAttribute("aria-checked"))).toEqual(["false", "false", "true"]);
    expect(radios().map((r) => r.textContent)).toEqual(["日樱浅粉白底，适合白天", "夜樱深紫灰底与紫水晶点缀", "跟随系统随 Windows 的明暗切换"]);
    const split = radios()[2].firstElementChild as HTMLElement;
    expect(split.getAttribute("aria-hidden")).toBe("true");
    // 两半是这一格的直接子元素，按文档顺序从左到右排
    const halves = [...split.children] as HTMLElement[];
    expect(halves.map((m) => [m.dataset.mode, m.dataset.tint])).toEqual([
      ["day", "moss"],
      ["night", "moss"],
    ]);
    for (const half of halves) {
      const { frame, lines, pills, children } = partsOf(half);
      expect([frame.parentElement, frame.dataset.mirror, frame.style.width, frame.style.height]).toEqual([half, "true", "108px", "72px"]);
      expect([lines, pills, children]).toEqual([2, [true], 2]);
    }
    // 四幅预览（两张单幅加跟随系统的两半）共用同一张花枝位图
    expect(canvases.draws).toHaveLength(4);
    expect(new Set(canvases.draws.map((draw) => draw.source)).size).toBe(1);
    act(() => radios()[0].click());
    expect(onChange.mock.calls).toEqual([["day"]]);
  });

  it("紧凑档不带说明，预览照画；预览矮下来后花枝框往上多挪、文字线只留一条，插画露出的部分不压到文字线", () => {
    view = render(<ModeCards compact value="day" accent="moss" options={[...OPTIONS, SYSTEM_OPTION]} onChange={vi.fn()} ariaLabel="明暗" />);
    expect(radios().map((r) => r.textContent)).toEqual(["日樱", "夜樱", "跟随系统"]);
    expect(document.querySelector('[role="radiogroup"]')?.hasAttribute("data-compact")).toBe(true);
    expect(minis().map((m) => partsOf(m).pills)).toEqual([[true], [true], [true]]);
    const px = (selector: string, prop: string) => {
      const m = new RegExp(`(?:^|[\\s;])${prop}: (-?\\d+)px;`).exec(ruleOf(selector));
      if (m === null) throw new Error(`${selector} 没有写明 ${prop}`);
      return Number(m[1]);
    };
    const height = px(".modes[data-compact] .mini", "height");
    expect(height).toBeLessThan(px(".mini", "height"));
    expect(ruleOf(".modes[data-compact] .copy > i + i")).toMatch(/display: none;/);
    // 预览下边框 1、内边距 8，往上依次是胶囊、上外边距 2 加间距 4、文字线
    const lineTop = height - 1 - 8 - px(".copy > b", "height") - 2 - 4 - px(".copy > i", "height");
    const branchBottom = 1 + px(".modes[data-compact] .branch", "top") + Number.parseInt(partsOf(minis()[0]).frame.style.height, 10);
    expect(branchBottom).toBeLessThanOrEqual(lineTop);
  });

  it("不开紧凑档时不带那一档的标记", () => {
    mount("day", "sakura");
    expect(document.querySelector('[role="radiogroup"]')?.hasAttribute("data-compact")).toBe(false);
  });

  it("选项重复是调用方的错误", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    expect(() => render(<ModeCards value="day" accent="sakura" options={[OPTIONS[0], OPTIONS[0]]} onChange={() => undefined} ariaLabel="明暗" />)).toThrow("重复的明暗");
  });
});

describe("排列", () => {
  it("有几个选项就一行几等分，不写死两列", () => {
    const rule = ruleOf(".modes");
    expect(rule).toMatch(/grid-auto-flow: column;/);
    expect(rule).toMatch(/grid-auto-columns: minmax\(0, 1fr\);/);
    expect(rule).not.toMatch(/grid-template-columns/);
  });
});

describe("卡片的按压回应", () => {
  it("按下时微缩到 0.99 并挂 tap 弹簧；减少动画时不缩放，瞬时降到 0.85 不透明度", () => {
    expect(ruleOf(".card")).toMatch(/transform var\(--sk-spring-tap-dur\) var\(--sk-spring-tap\)/);
    expect(ruleOf(".card:active")).toMatch(/transform: scale\(0\.99\);/);
    const reduced = ruleOf(":global([data-sk-reduced]) .card:active");
    expect(reduced).toMatch(/transform: none;/);
    expect(reduced).toMatch(/opacity: 0\.85;/);
    expect(reduced).toMatch(/transition: none;/);
  });
});

describe("选中外环", () => {
  it("外环画在卡片的常驻叠层上，选中时淡入；卡片本身不再一帧切换外环", () => {
    expect(ruleOf('.card[aria-checked="true"]')).not.toMatch(/outline/);
    expect(ruleOf(".card")).toMatch(/position: relative;/);
    const ring = ruleOf(".card::after");
    expect(ring).toMatch(/outline: 3px solid var\(--sk-accent-soft\);/);
    expect(ring).toMatch(/opacity: 0;/);
    expect(ring).toMatch(/transition: opacity var\(--sk-dur-hover\) var\(--sk-ease\);/);
    expect(ruleOf('.card[aria-checked="true"]::after')).toMatch(/opacity: 1;/);
  });
});

describe("单选圆", () => {
  it("选中时描边色与同卡外框、单选组圆点一样走悬停时长的过渡，不一帧切换", () => {
    expect(ruleOf('[aria-checked="true"] > .label > .radio')).toMatch(/border-color: var\(--sk-accent\);/);
    expect(ruleOf(".radio")).toMatch(/transition: border-color var\(--sk-dur-hover\) var\(--sk-ease\);/);
  });

  it("内圆平时按弹簧缩放出现，减少动画时瞬时到位", () => {
    expect(ruleOf(".radio::after")).toMatch(/transition: transform var\(--sk-spring-settle-dur\) var\(--sk-spring-settle\);/);
    expect(ruleOf(":global([data-sk-reduced]) .radio::after")).toMatch(/transition: none;/);
  });
});

describe("迷你预览的取色", () => {
  it.each(PAINTED_MODES)("%s：中性色取该明暗的预览令牌", (mode) => {
    for (const part of ["bg", "line", "line-2"]) expect(varIn(`.mini[data-mode="${mode}"]`, `--mini-${part}`)).toBe(`--sk-preview-${mode}-${part}`);
  });

  it("底色与边框、文字线、胶囊各取对应的私有变量：文字线是中性色，只有胶囊是强调色", () => {
    expect(ruleOf(".mini")).toMatch(/background: var\(--mini-bg\);/);
    expect(ruleOf(".mini")).toMatch(/border: 1px solid var\(--mini-line\);/);
    expect(ruleOf(".copy > i")).toMatch(/background: var\(--mini-line-2\);/);
    expect(ruleOf(".copy > b")).toMatch(/background: var\(--mini-accent\);/);
    expect(plain.match(/var\(--mini-accent\)/g)).toHaveLength(1);
  });

  it("六种明暗与强调色组合各取对应的预览强调色", () => {
    for (const mode of PAINTED_MODES) {
      for (const accent of ACCENT_NAMES) expect(varIn(`.mini[data-mode="${mode}"][data-tint="${accent}"]`, "--mini-accent")).toBe(`--sk-preview-${mode}-${accent}`);
    }
  });

  it("跟随系统不另设颜色：两半横排各占一半，中间以夜樱那半的左边框为界，不再叠放、不按对角线裁切", () => {
    expect(ruleOf(".split")).toMatch(/display: flex;/);
    expect(ruleOf(".split")).not.toMatch(/flex-direction/);
    expect(ruleOf(".split > .mini")).toMatch(/flex: 1;/);
    expect(ruleOf('.split > .mini[data-mode="day"]')).toMatch(/border-right: none;/);
    expect(ruleOf('.split > .mini[data-mode="night"]')).not.toMatch(/border-left:/);
    expect(plain).not.toMatch(/clip-path|grid-area|polygon\(/);
    expect(plain).not.toMatch(/data-mode="system"/);
  });

  it("花枝框挪出预览的右上角，探出去的部分由预览裁掉；定位压过插画组件自己的相对定位", () => {
    const mini = ruleOf(".mini");
    expect(mini).toMatch(/position: relative;/);
    expect(mini).toMatch(/overflow: hidden;/);
    const branch = ruleOf(".mini .branch");
    expect(branch).toMatch(/position: absolute;/);
    expect(branch).toMatch(/top: -22px;/);
    expect(branch).toMatch(/right: -8px;/);
  });

  it("图标与单选圆按名称的行高居中、整行顶端对齐：某一张的说明折行时三张卡仍在一条线上", () => {
    expect(ruleOf(".label")).toMatch(/align-items: flex-start;/);
    expect(ruleOf(".name")).toMatch(/line-height: var\(--sk-lh-small\);/);
    expect(ruleOf(".label > svg")).toContain("margin-top: calc((var(--sk-lh-small) - 16px) / 2);");
    expect(ruleOf(".radio")).toContain("margin-top: calc((var(--sk-lh-small) - 18px) / 2);");
  });

  it("引用的预览令牌都已在令牌文件里声明", () => {
    for (const m of css.matchAll(/var\((--sk-preview-[a-z0-9-]+)\)/g)) expect(tokens, m[1]).toContain(`${m[1]}:`);
  });
});
