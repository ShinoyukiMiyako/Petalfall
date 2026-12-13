// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { parseBody, parseHtml, parseInline, parseMarkdown, safeUrl, type Inline } from "./richtext-parse";

describe("链接放行", () => {
  it("只放行 http(s)", () => {
    expect(safeUrl(" https://modrinth.com/mod/sodium ")).toBe("https://modrinth.com/mod/sodium");
    expect(safeUrl("http://a.b")).toBe("http://a.b");
    for (const bad of ["javascript:alert(1)", "/relative", "file:///C:/x", "data:text/html,x", "https://", "https://a b"]) expect(safeUrl(bad)).toBeNull();
  });

  it("开启 httpsOnly 时拒绝 http 链接，默认行为不变", () => {
    expect(safeUrl("https://example.net/a", { httpsOnly: true })).toBe("https://example.net/a");
    expect(safeUrl("http://example.net/a", { httpsOnly: true })).toBeNull();
    expect(safeUrl("HTTP://example.net/a", { httpsOnly: true })).toBeNull();
    expect(safeUrl("http://example.net/a")).toBe("http://example.net/a");
  });

  it("parseMarkdown 开启 httpsOnly 时拒绝 Markdown 与裸写的 http 链接，不拆出查询串里的 https", () => {
    const md = [
      "# [标题](http://127.0.0.1/)",
      "",
      "[明文](http://example.net/)、**[加粗](HTTP://example.net/)**、*斜体 http://127.0.0.1/* 与 http://example.net/?next=https://evil.example/",
      "",
      "- 见 http://127.0.0.1/path 与 [安全](https://example.net/ok)",
    ].join("\n");
    const blocks = parseMarkdown(md, { httpsOnly: true });
    expect(blocks).toEqual([
      { t: "heading", c: [{ t: "text", v: "标题" }] },
      {
        t: "p",
        c: [
          { t: "text", v: "明文、" },
          { t: "strong", c: [{ t: "text", v: "加粗" }] },
          { t: "text", v: "、" },
          { t: "em", c: [{ t: "text", v: "斜体 http://127.0.0.1/" }] },
          { t: "text", v: " 与 http://example.net/?next=https://evil.example/" },
        ],
      },
      {
        t: "list",
        ordered: false,
        items: [[{ t: "p", c: [{ t: "text", v: "见 http://127.0.0.1/path 与 " }, { t: "link", href: "https://example.net/ok", c: [{ t: "text", v: "安全" }] }] }]],
      },
    ]);
    // 非插件调用保持兼容：未传 httpsOnly 时 http 链接照常解析
    expect(parseInline("[旧站](http://example.net/)")).toEqual([{ t: "link", href: "http://example.net/", c: [{ t: "text", v: "旧站" }] }]);
  });
});

describe("行内 Markdown", () => {
  it("粗体、斜体、代码、链接、图片、换行", () => {
    expect(parseInline("**粗** *斜* `x_y` [站](https://a.io) ![图](https://a.io/i.png)\n尾")).toEqual([
      { t: "strong", c: [{ t: "text", v: "粗" }] },
      { t: "text", v: " " },
      { t: "em", c: [{ t: "text", v: "斜" }] },
      { t: "text", v: " " },
      { t: "code", v: "x_y" },
      { t: "text", v: " " },
      { t: "link", href: "https://a.io", c: [{ t: "text", v: "站" }] },
      { t: "text", v: " " },
      { t: "image", src: "https://a.io/i.png", alt: "图" },
      { t: "br" },
      { t: "text", v: "尾" },
    ]);
  });

  it("不安全的链接只留文字，不安全的图片只留替代文字", () => {
    expect(parseInline("[点我](javascript:alert(1))")).toEqual([{ t: "text", v: "点我" }]);
    expect(parseInline("![坏图](file:///x.png)")).toEqual([{ t: "text", v: "坏图" }]);
  });

  it("链接目标里的成对括号属于目标，带标题的链接去掉标题", () => {
    expect(parseInline("[词条](https://en.wikipedia.org/wiki/Foo_(bar))。")).toEqual([
      { t: "link", href: "https://en.wikipedia.org/wiki/Foo_(bar)", c: [{ t: "text", v: "词条" }] },
      { t: "text", v: "。" },
    ]);
    expect(parseInline('[站](https://a.io "提示")')).toEqual([{ t: "link", href: "https://a.io", c: [{ t: "text", v: "站" }] }]);
  });

  it("转义字符、单词中的下划线、后接空格的星号都按字面", () => {
    expect(parseInline("\\*不是强调\\*")).toEqual([{ t: "text", v: "*不是强调*" }]);
    expect(parseInline("snake_case_name")).toEqual([{ t: "text", v: "snake_case_name" }]);
    expect(parseInline("2 * 3 * 4")).toEqual([{ t: "text", v: "2 * 3 * 4" }]);
  });

  it("裸链接自动成为链接，句末标点不并进去", () => {
    expect(parseInline("见 https://wiki.io/a.")).toEqual([
      { t: "text", v: "见 " },
      { t: "link", href: "https://wiki.io/a", c: [{ t: "text", v: "https://wiki.io/a" }] },
      { t: "text", v: "." },
    ]);
  });
});

describe("Markdown 块", () => {
  it("标题、段落、列表、代码块；分隔线不画；HTML 注释与标签剥掉", () => {
    const md = [
      "# 介绍 #",
      "",
      "第一段<br>第二行 &amp; <b>粗</b>",
      "",
      "---",
      "",
      "- 一",
      "  续行",
      "- 二",
      "",
      "1. 甲",
      "2. 乙",
      "",
      "```java",
      "int x = 1;",
      "```",
      "<!-- 注释 -->",
      "> 引用",
    ].join("\r\n");
    expect(parseMarkdown(md)).toEqual([
      { t: "heading", c: [{ t: "text", v: "介绍" }] },
      { t: "p", c: [{ t: "text", v: "第一段" }, { t: "br" }, { t: "text", v: "第二行 & 粗" }] },
      {
        t: "list",
        ordered: false,
        items: [[{ t: "p", c: [{ t: "text", v: "一" }, { t: "br" }, { t: "text", v: "续行" }] }], [{ t: "p", c: [{ t: "text", v: "二" }] }]],
      },
      { t: "list", ordered: true, items: [[{ t: "p", c: [{ t: "text", v: "甲" }] }], [{ t: "p", c: [{ t: "text", v: "乙" }] }]] },
      { t: "code", v: "int x = 1;" },
      { t: "p", c: [{ t: "text", v: "引用" }] },
    ]);
  });

  it("段落下一行的 === 或 --- 是 setext 标题", () => {
    expect(parseMarkdown("大标题\n===\n小标题\n---")).toEqual([
      { t: "heading", c: [{ t: "text", v: "大标题" }] },
      { t: "heading", c: [{ t: "text", v: "小标题" }] },
    ]);
  });

  it("空正文与只有空白、分隔线的正文没有任何块", () => {
    expect(parseMarkdown("")).toEqual([]);
    expect(parseMarkdown("\n   \n***\n")).toEqual([]);
  });

  it("没闭合的代码块吃到正文结尾", () => {
    expect(parseMarkdown("前\n```\na\nb")).toEqual([{ t: "p", c: [{ t: "text", v: "前" }] }, { t: "code", v: "a\nb" }]);
  });
});

describe("HTML 正文", () => {
  it("脚本、样式、表单整段丢弃，标题、段落、列表、代码块保留结构", () => {
    const html = `<script>alert(1)</script><style>p{}</style><h2>特性</h2><p>支持 <strong>Fabric</strong> 与 <a href="https://x.io">文档</a></p>
      <ul><li>一</li><li><p>二</p><p>三</p></li></ul><pre>code\n</pre><form><input value="x"></form><hr>`;
    expect(parseHtml(html)).toEqual([
      { t: "heading", c: [{ t: "text", v: "特性" }] },
      { t: "p", c: [{ t: "text", v: "支持 " }, { t: "strong", c: [{ t: "text", v: "Fabric" }] }, { t: "text", v: " 与 " }, { t: "link", href: "https://x.io", c: [{ t: "text", v: "文档" }] }] },
      {
        t: "list",
        ordered: false,
        items: [[{ t: "p", c: [{ t: "text", v: "一" }] }], [{ t: "p", c: [{ t: "text", v: "二" }] }, { t: "p", c: [{ t: "text", v: "三" }] }]],
      },
      { t: "code", v: "code" },
    ]);
  });

  it("不安全的链接与图片：链接只留文字，图片整个去掉；事件属性不会进入结果", () => {
    expect(parseHtml(`<p><a href="javascript:void(0)" onclick="x()">去</a><img src="data:image/png;base64,AA" onerror="x()"><img src="https://i.io/a.png" alt="截图"></p>`)).toEqual([
      { t: "p", c: [{ t: "text", v: "去" }, { t: "image", src: "https://i.io/a.png", alt: "截图" }] },
    ]);
  });

  it("图片带上原文写的像素尺寸，只写一边的只带那一边；百分比、零、非数字都不算", () => {
    const images = parseHtml(
      [
        '<img src="https://i.io/a.png" width="600" height="338">',
        '<img src="https://i.io/b.png" width="640px" height=" 360.5 ">',
        '<img src="https://i.io/c.png" width="100%" height="200">',
        '<img src="https://i.io/d.png" width="0" height="200">',
        '<img src="https://i.io/e.png" width="300">',
        '<img src="https://i.io/f.png" width="auto" height="auto">',
      ].join(""),
    ).flatMap((block) => (block.t === "p" ? block.c : []));
    expect(images.map((n) => (n.t === "image" ? n.size : "不是图片"))).toEqual([
      { width: 600, height: 338 },
      { width: 640, height: 360.5 },
      { height: 200 },
      { height: 200 },
      { width: 300 },
      undefined,
    ]);
    expect(images[5]).toEqual({ t: "image", src: "https://i.io/f.png", alt: "" });
    expect("size" in images[5]).toBe(false);
  });

  it("裸文字与行内元素并成段落，空白折叠；按格式分派", () => {
    expect(parseHtml("  前  <em>斜</em>\n\n后  ")).toEqual([{ t: "p", c: [{ t: "text", v: "前 " }, { t: "em", c: [{ t: "text", v: "斜" }] }, { t: "text", v: " 后" }] }]);
    expect(parseBody("**x**", "markdown")).toEqual([{ t: "p", c: [{ t: "strong", c: [{ t: "text", v: "x" }] }] }]);
    expect(parseBody("<b>x</b>", "html")).toEqual([{ t: "p", c: [{ t: "strong", c: [{ t: "text", v: "x" }] }] }]);
  });
});

describe("HTML 表格", () => {
  it("表头、跨列、格子里的图与链接照原样，标题排在表格前面；对齐取格子自己的，没写时依次看行与表格的 style", () => {
    const html = `<table align="right" style="text-align: center;"><caption>其他作品</caption>
      <tr><th colspan="2">名称</th></tr>
      <tr align="right"><td><a href="https://x.io/a"><img src="https://i.io/a.png" width="72" height="72" alt="甲"></a></td><td style="text-align:left">乙</td></tr></table>`;
    expect(parseHtml(html)).toEqual([
      { t: "p", c: [{ t: "text", v: "其他作品" }] },
      {
        t: "table",
        rows: [
          [{ header: true, colSpan: 2, c: [{ t: "p", c: [{ t: "text", v: "名称" }], align: "center" }] }],
          [
            {
              header: false,
              c: [{ t: "p", c: [{ t: "link", href: "https://x.io/a", c: [{ t: "image", src: "https://i.io/a.png", alt: "甲", size: { width: 72, height: 72 } }] }], align: "right" }],
            },
            { header: false, c: [{ t: "p", c: [{ t: "text", v: "乙" }] }] },
          ],
        ],
      },
    ]);
  });

  it("有跨行的格子时空行照留，下面各行不错列", () => {
    const td = (v: string) => ({ header: false, c: v === "" ? [] : [{ t: "p", c: [{ t: "text", v }] }] });
    expect(parseHtml('<table><tr><td rowspan="2">甲</td><td>乙</td></tr><tr><td></td></tr><tr><td>丙</td><td>丁</td></tr></table>')).toEqual([
      { t: "table", rows: [[{ ...td("甲"), rowSpan: 2 }, td("乙")], [td("")], [td("丙"), td("丁")]] },
    ]);
  });

  it("全是空格子的表格不画", () => {
    expect(parseHtml("<p>前</p><table><tr><td>&nbsp;</td><td></td></tr></table>")).toEqual([{ t: "p", c: [{ t: "text", v: "前" }] }]);
  });
});

// 下面几段的写法取自 Modrinth 上下载量靠前的工程，文字改短、只留标签与空行的结构
describe("平台的 Markdown 正文", () => {
  const body = (...lines: string[]) => parseBody(lines.join("\n"), "markdown");

  it("<center> 跨过空行包住整篇：图片、图片链接、标题里的链接都在，逐块居中", () => {
    expect(
      body(
        "<center>",
        '<img src="https://github.com/user-attachments/assets/logo" alt="logo"/> ',
        "",
        '<a href="https://discord.gg/abc"><img src="https://img.shields.io/discord/1?color=green&label=Discord" alt="discord"/></a> <a href="https://www.patreon.com/x"><img src="https://img.shields.io/endpoint.svg" alt="patreon"/> </a>',
        "",
        '<h3>安装说明见 <a href="https://github.com/x/y/wiki/Installation">这里</a>。',
        "",
        "</br>",
        "",
        "玩家直接放进 **mods** 文件夹。</h3>",
        "</center>",
      ),
    ).toEqual([
      { t: "p", align: "center", c: [{ t: "image", src: "https://github.com/user-attachments/assets/logo", alt: "logo" }] },
      {
        t: "p",
        align: "center",
        c: [
          { t: "link", href: "https://discord.gg/abc", c: [{ t: "image", src: "https://img.shields.io/discord/1?color=green&label=Discord", alt: "discord" }] },
          { t: "text", v: " " },
          { t: "link", href: "https://www.patreon.com/x", c: [{ t: "image", src: "https://img.shields.io/endpoint.svg", alt: "patreon" }, { t: "text", v: " " }] },
        ],
      },
      {
        t: "heading",
        align: "center",
        c: [
          { t: "text", v: "安装说明见 " },
          { t: "link", href: "https://github.com/x/y/wiki/Installation", c: [{ t: "text", v: "这里" }] },
          { t: "text", v: "。 " },
          { t: "br" },
          { t: "text", v: " 玩家直接放进 " },
          { t: "strong", c: [{ t: "text", v: "mods" }] },
          { t: "text", v: " 文件夹。" },
        ],
      },
    ]);
  });

  it("Markdown 与 HTML 混写：记号照常生效，HTML 段落里的换行只是空白，嵌进来的视频不画", () => {
    expect(
      body(
        "[![Discord](https://cdn.modrinth.com/data/cached_images/de7f.png)](https://caffeinemc.net/discord)",
        "",
        "<center>",
        ' <img src="https://cdn.modrinth.com/data/AANobbMI/images/5ca2.png" alt="对比"></img>',
        " <p>",
        "   <!-- 占位 -->",
        " </p>",
        "</center>",
        "",
        "兼容性很好，见 _说明_。",
        "",
        '<h1 id="installation">安装</h1>',
        "",
        '<p align="center" style="text-align: center;">',
        '  <a href="https://discord.gg/ab"><img src="https://tr7zw.github.io/Discord_Button_64.png" alt="Discord"></a>',
        '  <a href="https://github.com/tr7zw/x">GitHub</a>',
        "</p>",
        '<p><iframe src="https://www.youtube.com/embed/r" width="638"></iframe></p>',
        "",
        "- 超过 800 种 Pok&eacute;mon，用 <b>任意</b> 加载器",
      ),
    ).toEqual([
      { t: "p", c: [{ t: "link", href: "https://caffeinemc.net/discord", c: [{ t: "image", src: "https://cdn.modrinth.com/data/cached_images/de7f.png", alt: "Discord" }] }] },
      { t: "p", align: "center", c: [{ t: "image", src: "https://cdn.modrinth.com/data/AANobbMI/images/5ca2.png", alt: "对比" }] },
      { t: "p", c: [{ t: "text", v: "兼容性很好，见 " }, { t: "em", c: [{ t: "text", v: "说明" }] }, { t: "text", v: "。" }] },
      { t: "heading", c: [{ t: "text", v: "安装" }] },
      {
        t: "p",
        align: "center",
        c: [
          { t: "link", href: "https://discord.gg/ab", c: [{ t: "image", src: "https://tr7zw.github.io/Discord_Button_64.png", alt: "Discord" }] },
          { t: "text", v: " " },
          { t: "link", href: "https://github.com/tr7zw/x", c: [{ t: "text", v: "GitHub" }] },
        ],
      },
      {
        t: "list",
        ordered: false,
        items: [[{ t: "p", c: [{ t: "text", v: "超过 800 种 Pokémon，用 " }, { t: "strong", c: [{ t: "text", v: "任意" }] }, { t: "text", v: " 加载器" }] }]],
      },
    ]);
  });

  it("拿表格排版的图：间隔用的空行与空列去掉，地址里的 &amp; 还原", () => {
    const banner = (name: string) => `<td><a href="https://modrinth.com/mod/${name}"><img src="https://raw.githubusercontent.com/x/${name}.png?a=1&amp;b=2" width="410" height="115" /></a></td>`;
    const cell = (name: string) => ({
      header: false,
      c: [
        {
          t: "p",
          align: "center",
          c: [{ t: "link", href: `https://modrinth.com/mod/${name}`, c: [{ t: "image", src: `https://raw.githubusercontent.com/x/${name}.png?a=1&b=2`, alt: "", size: { width: 410, height: 115 } }] }],
        },
      ],
    });
    expect(
      body(
        '<table style="text-align: center;">',
        "<tbody>",
        `<tr>${banner("a")}<td>&emsp;&emsp;</td>${banner("b")}</tr>`,
        "<tr><td>&nbsp;</td><td>&nbsp;</td><td>&nbsp;</td></tr>",
        `<tr>${banner("c")}<td>&emsp;&emsp;</td>${banner("d")}</tr>`,
        "</tbody>",
        "</table>",
      ),
    ).toEqual([
      {
        t: "table",
        rows: [
          [cell("a"), cell("b")],
          [cell("c"), cell("d")],
        ],
      },
    ]);
  });

  it("Markdown 表格：对齐、行内记号、写成 \\| 的竖线；格数以表头为准，没有竖线的一行结束表格", () => {
    const p = (align: "center" | "right" | undefined, ...c: Inline[]) => [align === undefined ? { t: "p", c } : { t: "p", c, align }];
    const text = (v: string): Inline => ({ t: "text", v });
    expect(
      body(
        "支持情况",
        "| 版本 | 命令 | 备注 |",
        "|:---:|-----:|:---|",
        '| 1.19.4+ | `a \\| b` | <a href="https://x.io/a_b">文档</a> 与 **稳定** |',
        "| 1.12.2 | ![图](https://i.io/a.png) |",
        "| b1.7.3 | x | y | 多出来的 |",
        "表格之后",
      ),
    ).toEqual([
      { t: "p", c: [text("支持情况")] },
      {
        t: "table",
        rows: [
          [
            { header: true, c: p("center", text("版本")) },
            { header: true, c: p("right", text("命令")) },
            { header: true, c: p(undefined, text("备注")) },
          ],
          [
            { header: false, c: p("center", text("1.19.4+")) },
            { header: false, c: p("right", { t: "code", v: "a | b" }) },
            { header: false, c: p(undefined, { t: "link", href: "https://x.io/a_b", c: [text("文档")] }, text(" 与 "), { t: "strong", c: [text("稳定")] }) },
          ],
          [
            { header: false, c: p("center", text("1.12.2")) },
            { header: false, c: p("right", { t: "image", src: "https://i.io/a.png", alt: "图" }) },
            { header: false, c: [] },
          ],
          [
            { header: false, c: p("center", text("b1.7.3")) },
            { header: false, c: p("right", text("x")) },
            { header: false, c: p(undefined, text("y")) },
          ],
        ],
      },
      { t: "p", c: [text("表格之后")] },
    ]);
    // 没有分隔行的竖线只是文字
    expect(body("a | b", "c | d")).toEqual([{ t: "p", c: [text("a | b"), { t: "br" }, text("c | d")] }]);
  });

  it("安全规则与 CurseForge 的正文相同：只放行 http(s)，事件属性、脚本不进结果；认不得的标签只去掉标签，后文不受影响", () => {
    expect(
      body(
        '<a href="javascript:alert(1)" onclick="x()">去</a><img src="data:image/png;base64,AA" onerror="x()"><img src="//cdn.io/a.png">',
        "",
        '[点我](javascript:alert(1)) 与 [外<img src="file:///C:/x.png">](https://x.io)',
        "",
        "用 /title <title> 设置，见 <textarea> 与 <plaintext>。",
        "",
        "最后一段",
      ),
    ).toEqual([
      { t: "p", c: [{ t: "text", v: "去" }] },
      { t: "p", c: [{ t: "text", v: "点我 与 " }, { t: "link", href: "https://x.io", c: [{ t: "text", v: "外" }] }] },
      { t: "p", c: [{ t: "text", v: "用 /title 设置，见 与 。" }] },
      { t: "p", c: [{ t: "text", v: "最后一段" }] },
    ]);
  });

  it("代码里的标签、实体与星号都是字面，代码块不多不少一个换行", () => {
    expect(body("用 `Consumer<String>` 与 1 < 2 && 3 > 2", "", "```html", '<img src="https://i.io/a.png">', "", "&amp; **x**", "```", "", "<pre>", "a", "", "*b*", "</pre>")).toEqual([
      { t: "p", c: [{ t: "text", v: "用 " }, { t: "code", v: "Consumer<String>" }, { t: "text", v: " 与 1 < 2 && 3 > 2" }] },
      { t: "code", v: '<img src="https://i.io/a.png">\n\n&amp; **x**' },
      { t: "code", v: "a\n\n*b*" },
    ]);
  });

  it("链接文字就是网址时只有一个链接，指向 href；尖括号里的网址也是链接；<br> 后面的换行不再多换一行", () => {
    expect(body('见 <a href="https://x.io/?from=mr">https://x.io</a><br>', "与 <https://y.io/a_b_c>，还有 [https://z.io](https://z.io/w)")).toEqual([
      {
        t: "p",
        c: [
          { t: "text", v: "见 " },
          { t: "link", href: "https://x.io/?from=mr", c: [{ t: "text", v: "https://x.io" }] },
          { t: "br" },
          { t: "text", v: "与 " },
          { t: "link", href: "https://y.io/a_b_c", c: [{ t: "text", v: "https://y.io/a_b_c" }] },
          { t: "text", v: "，还有 " },
          { t: "link", href: "https://z.io/w", c: [{ t: "text", v: "https://z.io" }] },
        ],
      },
    ]);
  });

  it("一行写一个的徽章与按钮并排；夹着文字的、行尾写了两个空格的照旧换行", () => {
    const badge = (name: string) => ({ t: "link", href: `https://${name}.io`, c: [{ t: "image", src: `https://i.io/${name}.png`, alt: name }] });
    expect(body("[![a](https://i.io/a.png)](https://a.io)", "[![b](https://i.io/b.png)](https://b.io)", '<a href="https://c.io"><img src="https://i.io/c.png" alt="c"></a>  ', "![e](https://i.io/e.png)", "说明", '<a href="https://d.io">d</a>')).toEqual([
      {
        t: "p",
        c: [
          badge("a"),
          { t: "text", v: " " },
          badge("b"),
          { t: "text", v: " " },
          badge("c"),
          { t: "text", v: " " },
          { t: "br" },
          { t: "image", src: "https://i.io/e.png", alt: "e" },
          { t: "br" },
          { t: "text", v: "说明" },
          { t: "br" },
          { t: "link", href: "https://d.io", c: [{ t: "text", v: "d" }] },
        ],
      },
    ]);
  });

  it("没写结尾的 <a> 与 <b>：后面各段的链接照常，段与段之间不多出空段落", () => {
    expect(body('<a href="https://x.io">甲', "", "[乙](https://y.io)")).toEqual([
      { t: "p", c: [{ t: "link", href: "https://x.io", c: [{ t: "text", v: "甲" }] }] },
      { t: "p", c: [{ t: "link", href: "https://y.io", c: [{ t: "text", v: "乙" }] }] },
    ]);
    expect(body("<b>甲", "", "乙")).toEqual([
      { t: "p", c: [{ t: "strong", c: [{ t: "text", v: "甲" }] }] },
      { t: "p", c: [{ t: "strong", c: [{ t: "text", v: "乙" }] }] },
    ]);
  });

  it("没写结尾的标签包住后面整篇时，标题、列表与段落照旧分开，各自带上粗体或链接", () => {
    const strong = (v: string): Inline => ({ t: "strong", c: [{ t: "text", v }] });
    expect(body("<b>甲", "", "- 一", "- 二", "", "## 标题", "", "尾")).toEqual([
      { t: "p", c: [strong("甲")] },
      { t: "list", ordered: false, items: [[{ t: "p", c: [strong("一")] }], [{ t: "p", c: [strong("二")] }]] },
      { t: "heading", c: [strong("标题")] },
      { t: "p", c: [strong("尾")] },
    ]);
    const link = (href: string, v: string): Inline => ({ t: "link", href, c: [{ t: "text", v }] });
    expect(body('<a href="https://x.io">甲', "", "## 标题", "", '<table><tr><td><a href="https://y.io">乙</a></td><td>丙</td></tr></table>')).toEqual([
      { t: "p", c: [link("https://x.io", "甲")] },
      { t: "heading", c: [link("https://x.io", "标题")] },
      {
        t: "table",
        rows: [
          [
            { header: false, c: [{ t: "p", c: [link("https://y.io", "乙")] }] },
            { header: false, c: [{ t: "p", c: [link("https://x.io", "丙")] }] },
          ],
        ],
      },
    ]);
  });

  it("直接写在 <ul> 里的内容不丢：下一层列表并进上一项，排在各项前面的放到列表前面", () => {
    const p = (v: string) => ({ t: "p", c: [{ t: "text", v }] });
    expect(body("<ul>说明", "<li>一</li>", "", "<ul><li>一之一</li></ul>", "", "<li>二</li>", "</ul>", "", "<ul>只有文字</ul>")).toEqual([
      p("说明"),
      { t: "list", ordered: false, items: [[p("一"), { t: "list", ordered: false, items: [[p("一之一")]] }], [p("二")]] },
      p("只有文字"),
    ]);
  });

  it("引号写漏、写多的标签照浏览器的读法生效，不当文字显示", () => {
    expect(
      body("[<img alt='Bob's Mods' width='400' src='https://i.io/a.png'>](https://x.io)", "", '<img src="https://i.io/b.png" width="400";">', "", '<p style=color: red;">一</p>'),
    ).toEqual([
      { t: "p", c: [{ t: "link", href: "https://x.io", c: [{ t: "image", src: "https://i.io/a.png", alt: "Bob", size: { width: 400 } }] }] },
      { t: "p", c: [{ t: "image", src: "https://i.io/b.png", alt: "", size: { width: 400 } }] },
      { t: "p", c: [{ t: "text", v: "一" }] },
    ]);
  });

  it("没写结尾的锚点不让同一段里后面的链接失效", () => {
    expect(body('## <a id="install"/>见 [文档](https://x.io)')).toEqual([
      { t: "heading", c: [{ t: "text", v: "见 " }, { t: "link", href: "https://x.io", c: [{ t: "text", v: "文档" }] }] },
    ]);
  });

  it("地址用尖括号括起来的链接与图片", () => {
    expect(body("见 [文档](<https://x.io/a_b>) ![图](<https://i.io/a.png>)")).toEqual([
      {
        t: "p",
        c: [{ t: "text", v: "见 " }, { t: "link", href: "https://x.io/a_b", c: [{ t: "text", v: "文档" }] }, { t: "text", v: " " }, { t: "image", src: "https://i.io/a.png", alt: "图" }],
      },
    ]);
  });

  // 插件宿主按 parseMarkdown 的写法逐条核对说明块里的链接，这里多认一种链接，那边就漏掉一种
  it("parseMarkdown 不认 HTML 的链接与图片，也不认表格", () => {
    expect(parseMarkdown('<a href="https://x.io">甲</a><img src="https://i.io/a.png">\n\n|a|b|\n|-|-|')).toEqual([
      { t: "p", c: [{ t: "text", v: "甲" }] },
      { t: "p", c: [{ t: "text", v: "|a|b|" }, { t: "br" }, { t: "text", v: "|-|-|" }] },
    ]);
  });
});

describe("更新说明", () => {
  it("版本标题、条目列表与行内代码按受限节点树给出，HTML 注入被剥掉只留文字", () => {
    const notes = "## 0.2.1\n\n- 发现页支持按实例筛选\n- 修复 `config.json` 损坏时无法启动 <script>alert(1)</script>\n\n详见 [发布页](https://github.com/x/y/releases)";
    expect(parseMarkdown(notes)).toEqual([
      { t: "heading", c: [{ t: "text", v: "0.2.1" }] },
      {
        t: "list",
        ordered: false,
        items: [
          [{ t: "p", c: [{ t: "text", v: "发现页支持按实例筛选" }] }],
          [{ t: "p", c: [{ t: "text", v: "修复 " }, { t: "code", v: "config.json" }, { t: "text", v: " 损坏时无法启动 alert(1)" }] }],
        ],
      },
      { t: "p", c: [{ t: "text", v: "详见 " }, { t: "link", href: "https://github.com/x/y/releases", c: [{ t: "text", v: "发布页" }] }] },
    ]);
  });

  it("空说明与只有空白的说明：没有任何节点", () => {
    expect(parseMarkdown("")).toEqual([]);
    expect(parseMarkdown("  \n\n\t\n")).toEqual([]);
  });
});

describe("裸链接与全角标点", () => {
  it.each([
    ["见 https://wiki.io/b，还有别的", "https://wiki.io/b", "，还有别的"],
    ["地址 https://a.io/x。", "https://a.io/x", "。"],
    ["（https://a.io/y）", "https://a.io/y", "）"],
    ["打开 https://a.io/z、或者", "https://a.io/z", "、或者"],
    ["看 https://a.io/p?q=1.", "https://a.io/p?q=1", "."],
    ["访问https://a.io/v。", "https://a.io/v", "。"],
  ])("%s：地址止于全角或句末标点", (source, href, after) => {
    const nodes = parseInline(source);
    expect(nodes.find((n) => n.t === "link")).toEqual({ t: "link", href, c: [{ t: "text", v: href }] });
    expect(nodes[nodes.length - 1]).toEqual({ t: "text", v: after });
  });
});

describe("裸链接的起点", () => {
  it("紧跟在英文字母、数字或下划线之后的 http 不算链接", () => {
    expect(parseInline("xhttps://a.io").some((n) => n.t === "link")).toBe(false);
    expect(parseInline("9https://a.io").some((n) => n.t === "link")).toBe(false);
    expect(parseInline("_https://a.io").some((n) => n.t === "link")).toBe(false);
  });
});
