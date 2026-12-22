import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8").replace(/\r\n/g, "\n").replace(/\/\*[\s\S]*?\*\//g, "");

describe("全局视觉隐藏类 sk-sr-only", () => {
  it("只给读屏：绝对定位、1px 见方、裁成不可见、不折行；不写 display 或 visibility，元素仍留在无障碍树里", () => {
    const rule = /(?:^|\n)\.sk-sr-only\s*\{([^}]*)\}/.exec(read("./base.css"));
    if (rule === null) throw new Error("base.css 里没有 .sk-sr-only 规则");
    const decls = rule[1]
      .split(";")
      .map((part) => part.trim())
      .filter((part) => part !== "")
      .map((part) => {
        const at = part.indexOf(":");
        return [part.slice(0, at).trim(), part.slice(at + 1).trim()];
      });
    expect(Object.fromEntries(decls)).toEqual({
      position: "absolute",
      width: "1px",
      height: "1px",
      overflow: "hidden",
      "clip-path": "inset(50%)",
      "white-space": "nowrap",
    });
  });

  it("主窗口与引导程序两个入口都引入 base.css：引导程序只有 Tailwind 预检，没有它的 sr-only 工具类", () => {
    expect(read("./theme.css")).toMatch(/@import "\.\/base\.css";/);
    expect(read("../setup/setup.css")).toMatch(/@import "\.\.\/styles\/base\.css";/);
  });
});

/** 样式表里 @media (forced-colors: active) 块内的各条规则，按出现顺序：选择器列表与声明表。 */
function forcedColorsRules(path: string): { selectors: string[]; decls: Record<string, string> }[] {
  const css = read(path);
  const head = /@media\s*\(forced-colors:\s*active\)\s*\{/.exec(css);
  if (head === null) throw new Error(`${path} 里没有 forced-colors 媒体查询`);
  const from = head.index + head[0].length;
  let depth = 1;
  let to = from;
  while (depth > 0) {
    if (to >= css.length) throw new Error(`${path} 里 forced-colors 媒体查询的括号没有配对`);
    if (css[to] === "{") depth++;
    else if (css[to] === "}") depth--;
    to++;
  }
  return [...css.slice(from, to - 1).matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((rule) => ({
    selectors: rule[1].split(",").map((s) => s.trim()),
    decls: Object.fromEntries(
      rule[2]
        .split(";")
        .map((part) => part.trim())
        .filter((part) => part !== "")
        .map((part) => {
          const at = part.indexOf(":");
          return [part.slice(0, at).trim(), part.slice(at + 1).trim()];
        }),
    ),
  }));
}

describe("系统对比度主题（forced colors）", () => {
  it("全局补系统色 outline：选中态内描在前、键盘聚焦环在后，都带 !important 压过组件基础规则里的 outline: none；下拉与菜单的方向键高亮项铺 Highlight 底、项内字与图标换 HighlightText", () => {
    expect(forcedColorsRules("./base.css")).toEqual([
      {
        selectors: ['[aria-checked="true"]', '[aria-selected="true"]', '[aria-pressed="true"]', '[aria-current="page"]'],
        decls: { outline: "2px solid Highlight !important", "outline-offset": "-2px !important" },
      },
      {
        selectors: ["[data-highlight]"],
        decls: { "background-color": "Highlight !important", color: "HighlightText !important" },
      },
      { selectors: ["[data-highlight] *"], decls: { color: "HighlightText !important" } },
      {
        selectors: [":focus-visible"],
        decls: { outline: "2px solid Highlight !important", "outline-offset": "2px !important" },
      },
    ]);
  });

  it("进度条的填充与光带退出强制配色、改用系统强调色，轨道用 outline 画边界不改高度", () => {
    expect(forcedColorsRules("../ui/ProgressBar.module.css")).toEqual([
      { selectors: [".bar"], decls: { outline: "1px solid CanvasText" } },
      { selectors: [".fill", ".indeterminate"], decls: { "forced-color-adjust": "none", background: "Highlight" } },
    ]);
  });

  it("滑块获得焦点的原生 input 整体透明，键盘聚焦时系统色 outline 画在圆钮上", () => {
    expect(forcedColorsRules("../ui/Slider.module.css")).toEqual([
      { selectors: [".input:focus-visible ~ .thumb .knob"], decls: { outline: "2px solid Highlight", "outline-offset": "2px" } },
    ]);
  });

  it("花瓣画布与樱花林全景不受系统配色约束，对比度主题下整层不显示", () => {
    expect(forcedColorsRules("../art/petals/PetalCanvas.module.css")).toEqual([{ selectors: [".canvas"], decls: { display: "none" } }]);
    expect(forcedColorsRules("../art/panorama/PanoramaBackdrop.module.css")).toEqual([{ selectors: [".backdrop"], decls: { display: "none" } }]);
  });
});

describe("视觉隐藏只用全局类", () => {
  /** 视觉隐藏的标志写法：裁成不可见。只有它会把元素整个裁掉，别处正常的裁切（圆角、遮罩、背景）不写这两种。 */
  const hidesVisually = (css: string) => /clip-path\s*:\s*inset\(\s*50%\s*\)/.test(css) || /(?<![\w-])clip\s*:\s*rect\(/.test(css);

  /**
   * 实例库卡片按卡宽收起第四项统计：条件规则作用在既有的列表项上，套不了类名，只能照抄一份 sk-sr-only 的声明
   * （逐条比对在 pages/library/library-layout.test.ts）。这条规则改了或删了，这里的例外跟着改。
   */
  const LIBRARY = "pages/library/library.module.css";
  const LIBRARY_KEPT = /@container\s*\(width < \d+px\)\s*\{\s*\.stats > li:nth-child\(n \+ 4\)\s*\{[^}]*\}\s*\}/;
  /** 通知在弹窗旁收成窄条时，标题与正文看不见但照常播报：同样是容器查询里的条件规则，套不了类名。 */
  const TOAST = "ui/Toast.module.css";
  const TOAST_KEPT = /\.toast \.title,\s*\.toast \.body\s*\{[^}]*\}/;
  const KEPT = new Map([
    [LIBRARY, LIBRARY_KEPT],
    [TOAST, TOAST_KEPT],
  ]);

  it("判据认得出两种写法：全局类本身那份、旧式的 clip: rect", () => {
    expect(hidesVisually(read("./base.css"))).toBe(true);
    expect(hidesVisually(".a {\n  clip: rect(0 0 0 0);\n}")).toBe(true);
    expect(hidesVisually(".a{clip:rect(1px,1px,1px,1px)}")).toBe(true);
    expect(hidesVisually(".a {\n  background-clip: padding-box;\n  clip-path: inset(0 round 8px);\n}")).toBe(false);
  });

  it("除登记过的容器查询外，任何模块样式都不自写视觉隐藏：只给读屏、不占位的元素一律用 sk-sr-only", () => {
    const modules = readdirSync(new URL("../", import.meta.url), { recursive: true, encoding: "utf8" })
      .map((path) => path.replace(/\\/g, "/"))
      .filter((path) => path.endsWith(".module.css"));
    expect(modules).toEqual(expect.arrayContaining([LIBRARY, "ui/LabelSlot.module.css", "shell/DownloadPeek.module.css"]));
    const offenders = modules.filter((path) => {
      const css = read(`../${path}`);
      const kept = KEPT.get(path);
      if (kept === undefined) return hidesVisually(css);
      if (!kept.test(css)) throw new Error(`${path} 里没有登记的那条容器查询了，例外跟着改`);
      return hidesVisually(css.replace(kept, ""));
    });
    expect(offenders).toEqual([]);
  });
});
