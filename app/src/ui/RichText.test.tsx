// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { render, stubMatchMedia, type Rendered } from "../test/dom";
import { ExternalLinkProvider, useExternalLinkOpener } from "./external-link";
import { BODY_IMAGE_SLOTS, RemoteImageProvider, type RemoteImageResolver, type RemoteImageScope } from "./remote-image";
import { parseBody, parseHtml, parseMarkdown, type Block } from "./richtext-parse";
import { HOLD_FAILED_AFTER_MS, RICH_IMAGE_MAX_WIDTH, richImageBox, richImageSize, RichText } from "./RichText";

let view: Rendered | undefined;
let observers: { callback: IntersectionObserverCallback; targets: Element[] }[];
let resolved: string[];
let scopes: RemoteImageScope[];
let opened: string[];

beforeEach(() => {
  stubMatchMedia(false);
  stubCanvas();
  observers = [];
  resolved = [];
  scopes = [];
  opened = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      private entry: (typeof observers)[number];
      constructor(callback: IntersectionObserverCallback) {
        this.entry = { callback, targets: [] };
        observers.push(this.entry);
      }
      observe(el: Element) {
        this.entry.targets.push(el);
      }
      disconnect() {
        this.entry.targets = [];
      }
    },
  );
  vi.stubGlobal("fetch", vi.fn(async (url: string) => (url.includes("broken") ? { ok: false, status: 404 } : { ok: true, status: 200, blob: async () => new Blob([url]) })));
  vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 1280, height: 720, close: vi.fn() })));
  vi.spyOn(console, "warn").mockImplementation(() => {});
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

function mount(blocks: readonly Block[], imageScope?: RemoteImageScope, resolve?: RemoteImageResolver) {
  view = render(
    <RemoteImageProvider
      resolve={
        resolve ??
        (async (url, scope) => {
          resolved.push(url);
          scopes.push(scope);
          return `asset://${url}`;
        })
      }
    >
      <ExternalLinkProvider open={(url) => opened.push(url)}>
        <RichText blocks={blocks} imageScope={imageScope} />
      </ExternalLinkProvider>
    </RemoteImageProvider>,
  );
  return view.container;
}

async function crossViewport(isIntersecting: boolean) {
  await act(async () => {
    for (const o of observers) for (const target of o.targets) o.callback([{ isIntersecting, target } as unknown as IntersectionObserverEntry], {} as IntersectionObserver);
  });
  for (let i = 0; i < 5; i++) await settle();
}

const scrollAllIntoView = () => crossViewport(true);

describe("配图尺寸", () => {
  it("按原图比例缩到最宽 640，小图不放大，极扁的图高度至少 1", () => {
    expect(RICH_IMAGE_MAX_WIDTH).toBe(640);
    expect(richImageSize(1280, 720)).toEqual({ width: 640, height: 360 });
    expect(richImageSize(300, 200)).toEqual({ width: 300, height: 200 });
    expect(richImageSize(640, 480)).toEqual({ width: 640, height: 480 });
    expect(richImageSize(641, 641)).toEqual({ width: 640, height: 640 });
    expect(richImageSize(4000, 1)).toEqual({ width: 640, height: 1 });
  });

  it("原文写了宽高就照写的显示，取图前已知；没写的等解码，在那之前没有尺寸", () => {
    expect(richImageBox({ width: 1000, height: 500 }, null)).toEqual({ width: 640, height: 320 });
    expect(richImageBox({ width: 300, height: 150 }, { width: 1280, height: 720 })).toEqual({ width: 300, height: 150 });
    expect(richImageBox(undefined, null)).toBeNull();
    expect(richImageBox(undefined, { width: 1280, height: 720 })).toEqual({ width: 640, height: 360 });
  });

  it("只写了一边的等解码后按原图比例推出另一边，仍不超过最大宽度", () => {
    expect(richImageBox({ width: 160 }, null)).toBeNull();
    expect(richImageBox({ width: 160 }, { width: 1280, height: 720 })).toEqual({ width: 160, height: 90 });
    expect(richImageBox({ height: 42 }, { width: 400, height: 120 })).toEqual({ width: 140, height: 42 });
    expect(richImageBox({ width: 1600 }, { width: 800, height: 400 })).toEqual({ width: 640, height: 320 });
  });
});

describe("RichText", () => {
  it("更新说明：标题一律降为 h4，列表、行内代码与段落按原顺序画出，不产生任何原始 HTML", () => {
    const container = mount(parseMarkdown("# 0.2.1\n\n1. 第一条\n2. 第二条 `--sk-accent`\n\n- 无序\n\n```\nfn main() {}\n```\n\n<b>粗</b> 与 <img src=x onerror=alert(1)>"));
    const body = container.firstElementChild as HTMLElement;
    expect([...body.children].map((el) => el.tagName)).toEqual(["H4", "OL", "UL", "PRE", "P"]);
    expect(body.querySelector("h4")?.textContent).toBe("0.2.1");
    expect([...body.querySelectorAll("ol > li")].map((li) => li.textContent)).toEqual(["第一条", "第二条 --sk-accent"]);
    expect(body.querySelector("ol code")?.textContent).toBe("--sk-accent");
    expect(body.querySelector("pre > code")?.textContent).toBe("fn main() {}");
    expect(body.querySelector(":scope > p")?.textContent).toBe("粗 与");
    expect(body.querySelectorAll("b, img, script")).toHaveLength(0);
  });

  it("链接不在启动器窗口里跳转、不带来源信息；非 http(s) 的链接只剩文字", () => {
    mount(parseMarkdown("见 [文档](https://docs.io/a) 与 https://wiki.io/b，还有 [坏链接](javascript:alert(1))"));
    const links = [...document.querySelectorAll("a")];
    expect(links.map((a) => [a.getAttribute("href"), a.getAttribute("target"), a.getAttribute("rel")])).toEqual([
      ["https://docs.io/a", "_blank", "noreferrer noopener"],
      ["https://wiki.io/b", "_blank", "noreferrer noopener"],
    ]);
    expect(document.body.textContent).toContain("坏链接");
  });

  // 打开外部网址只有一个出口（外壳注入，失败经统一错误处理提示）；链接自己的默认行为一律拦下
  it("点击与中键点击都交给外壳注入的打开方式，每次一条、地址原样，默认行为被拦下", () => {
    mount(parseMarkdown("见 [文档](https://docs.io/a?x=1#h) 与 https://wiki.io/b"));
    const [docs, wiki] = [...document.querySelectorAll("a")];
    const click = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
    act(() => {
      docs.dispatchEvent(click);
    });
    expect(click.defaultPrevented).toBe(true);
    expect(opened).toEqual(["https://docs.io/a?x=1#h"]);

    const middle = new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 });
    act(() => {
      wiki.dispatchEvent(middle);
    });
    expect(middle.defaultPrevented).toBe(true);
    expect(opened).toEqual(["https://docs.io/a?x=1#h", "https://wiki.io/b"]);

    // 右键是上下文菜单，不是打开
    const right = new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 2 });
    act(() => {
      wiki.dispatchEvent(right);
    });
    expect(right.defaultPrevented).toBe(false);
    expect(opened).toHaveLength(2);
  });

  it("不在 ExternalLinkProvider 里打开链接是装配错误，直接抛，不悄悄退回别的打开方式", () => {
    let open: ((url: string) => void) | undefined;
    function Probe() {
      open = useExternalLinkOpener();
      return null;
    }
    view = render(<Probe />);
    if (open === undefined) throw new Error("探针没有渲染");
    const call = open;
    expect(() => call("https://docs.io/a")).toThrow("ExternalLinkProvider");
  });

  it("HTML 正文同样只画受限节点", () => {
    const container = mount(parseHtml('<h2>特性</h2><ul><li>快</li><li><strong>稳</strong></li></ul><script>alert(1)</script>'));
    const body = container.firstElementChild as HTMLElement;
    expect([...body.children].map((el) => el.tagName)).toEqual(["H4", "UL"]);
    expect(body.querySelector("strong")?.textContent).toBe("稳");
    expect(body.textContent).not.toContain("alert");
  });

  it("配图进入视口附近才经外壳解析取图，画成按比例缩小的 Canvas；取不到的图整个不显示", async () => {
    mount(parseMarkdown("![截图](https://cdn.io/shot.gif)\n\n![坏图](https://cdn.io/broken.png)"));
    expect(resolved).toEqual([]);
    await scrollAllIntoView();
    // 坏图答 404：重新登记过一次，还是取不到
    expect(resolved).toEqual(["https://cdn.io/shot.gif", "https://cdn.io/broken.png", "https://cdn.io/broken.png"]);
    const pictures = [...document.querySelectorAll('[role="img"]')];
    expect(pictures.map((el) => el.getAttribute("aria-label"))).toEqual(["截图"]);
    const canvas = pictures[0].querySelector("canvas");
    if (canvas === null) throw new Error("配图没有画进 Canvas");
    expect((pictures[0] as HTMLElement).style.width).toBe("640px");
    expect((pictures[0] as HTMLElement).style.aspectRatio).toBe("640 / 360");
    expect([canvas.width, canvas.height]).toEqual([640, 360]);
    expect(document.querySelectorAll("img")).toHaveLength(0);
  });

  it("链接里只有图、图又取不到时留下文字：有替代文字用它，没有就写网址；旁边另有文字的不补", async () => {
    mount(
      parseHtml(
        `<p><a href="https://discord.gg/a"><img src="https://cdn.io/broken-1.svg" alt="Discord"></a>
         <a href="https://github.com/x/y/"><strong><img src="https://cdn.io/broken-2.svg"></strong></a>
         <a href="https://x.io"><img src="https://cdn.io/broken-3.svg" alt="图标"> 官网</a>
         <a href="https://modrinth.com/mod/z"><img src="https://cdn.io/ok.png"></a></p>`,
      ),
    );
    const texts = () => [...document.querySelectorAll("a")].map((a) => a.textContent?.trim());
    expect(texts()).toEqual(["", "", "官网", ""]);
    await scrollAllIntoView();
    expect(texts()).toEqual(["Discord", "github.com/x/y", "官网", ""]);
    // 取到了的没有替代文字，读屏念网址，不是一个没有名字的链接
    expect(document.querySelector('a [role="img"]')?.getAttribute("aria-label")).toBe("modrinth.com/mod/z");
  });

  it("一个链接里有好几张图都取不到：有替代文字的只写替代文字，都没有的网址只写一遍", async () => {
    mount(
      parseBody(
        "[![](https://cdn.io/broken-1.svg)![Twitter](https://cdn.io/broken-2.svg)![](https://cdn.io/broken-3.svg)](https://twitter.com/x)[![](https://cdn.io/broken-4.svg)![](https://cdn.io/broken-5.svg)](https://x.io)",
        "markdown",
      ),
    );
    await scrollAllIntoView();
    expect([...document.querySelectorAll("a")].map((a) => a.textContent)).toEqual(["Twitter", "x.io"]);
  });

  it("平台正文的表格与对齐：表头用 th、跨列照写，表格放在自己的横向滚动块里，居中的段落与标题带标记", () => {
    const container = mount(parseBody("<center>\n\n# 标题\n\n说明\n\n</center>\n\n| 命令 | 说明 |\n|---|:-:|\n| `/a` | [文档](https://x.io) |\n\n<table><tr><td colspan=2>整行</td></tr><tr><td>甲</td><td>乙</td></tr></table>", "markdown"));
    const body = container.firstElementChild as HTMLElement;
    expect([...body.children].map((el) => [el.tagName, el.getAttribute("data-align")])).toEqual([
      ["H4", "center"],
      ["P", "center"],
      ["DIV", null],
      ["DIV", null],
    ]);
    const [markdown, html] = [...body.querySelectorAll("div > table")];
    expect([...markdown.querySelectorAll("tr")].map((tr) => [...tr.children].map((cell) => [cell.tagName, cell.textContent]))).toEqual([
      [["TH", "命令"], ["TH", "说明"]],
      [["TD", "/a"], ["TD", "文档"]],
    ]);
    expect(markdown.querySelector("a")?.getAttribute("href")).toBe("https://x.io");
    expect(markdown.querySelector("tr:last-child > td:last-child > p")?.getAttribute("data-align")).toBe("center");
    expect(html.querySelector("td")?.getAttribute("colspan")).toBe("2");
  });

  it("写了宽高的配图取图之前就按比例占好位置，解码后尺寸不变，图画进同一格", async () => {
    mount(parseHtml('<p>前</p><img src="https://cdn.io/banner.png" alt="横幅" width="1000" height="250"><p>后</p>'));
    const slot = document.querySelector<HTMLElement>("[data-reserved]");
    if (slot === null) throw new Error("写了宽高的配图应该先占位");
    expect([slot.style.width, slot.style.aspectRatio]).toEqual(["640px", "640 / 160"]);
    expect(slot.hasAttribute("data-ready")).toBe(false);
    expect(slot.querySelector("canvas")).toBeNull();

    await scrollAllIntoView();
    // 原图 1280 × 720，与写的比例不同：照写的显示，位置不变
    expect(document.querySelector("[data-reserved]")).toBe(slot);
    expect([slot.style.width, slot.style.aspectRatio]).toEqual(["640px", "640 / 160"]);
    expect(slot.hasAttribute("data-ready")).toBe(true);
    expect(slot.getAttribute("role")).toBe("img");
    expect(slot.getAttribute("aria-label")).toBe("横幅");
    const canvas = slot.querySelector("canvas");
    if (canvas === null) throw new Error("配图没有画进占好的格子");
    expect([canvas.width, canvas.height]).toEqual([640, 160]);
  });

  it("没写宽高的配图解码前不占高度，也不垫骨架", () => {
    mount(parseMarkdown("![截图](https://cdn.io/shot.png)"));
    const slot = document.querySelector<HTMLElement>("p > span");
    if (slot === null) throw new Error("配图位没有渲染");
    expect(slot.hasAttribute("data-reserved")).toBe(false);
    expect(slot.style.width).toBe("");
    expect(slot.style.aspectRatio).toBe("");
  });

  it("配图默认按缩略图登记，传 body 时按介绍与更新日志里的配图登记", async () => {
    mount(parseMarkdown("![甲](https://cdn.io/a.png)"));
    await scrollAllIntoView();
    view?.unmount();
    observers = [];
    mount(parseMarkdown("![乙](https://i.imgur.com/b.png)"), "body");
    await scrollAllIntoView();
    expect(resolved).toEqual(["https://cdn.io/a.png", "https://i.imgur.com/b.png"]);
    expect(scopes).toEqual(["thumb", "body"]);
  });

  it(`介绍与更新日志里的配图同时至多登记 ${BODY_IMAGE_SLOTS} 张，登记完一张才放下一张；卸载时还在排队的不再登记`, async () => {
    const calls: { url: string; finish: () => void }[] = [];
    const resolve: RemoteImageResolver = (url) => new Promise((done) => calls.push({ url, finish: () => done(`asset://${url}`) }));
    const urls = Array.from({ length: BODY_IMAGE_SLOTS + 2 }, (_, i) => `https://i.imgur.com/${i}.png`);
    mount(parseMarkdown(urls.map((url, i) => `![图${i}](${url})`).join("\n\n")), "body", resolve);
    await scrollAllIntoView();
    expect(calls.map((call) => call.url)).toEqual(urls.slice(0, BODY_IMAGE_SLOTS));

    await act(async () => calls[0].finish());
    for (let i = 0; i < 5; i++) await settle();
    expect(calls.map((call) => call.url)).toEqual(urls.slice(0, BODY_IMAGE_SLOTS + 1));

    view?.unmount();
    view = undefined;
    // 卸载前已在登记的照常收尾、归还名额，排在最后的那张没有人要了
    await act(async () => {
      for (const call of calls.slice(1)) call.finish();
    });
    for (let i = 0; i < 5; i++) await settle();
    expect(calls).toHaveLength(BODY_IMAGE_SLOTS + 1);
  });

  it("写了宽高的配图很快就取不到时当场收起成替代文字", async () => {
    mount(parseHtml('<p>前</p><p><a href="https://x.io"><img src="https://cdn.io/broken.png" alt="横幅" width="1000" height="250"></a></p><p>后</p>'), "body");
    await scrollAllIntoView();
    expect(document.querySelector("[data-reserved]")).toBeNull();
    expect(document.querySelector("a")?.textContent).toBe("横幅");
  });

  it("写了宽高的配图过了一阵才取不到：正在视口里就留着位置、撤掉骨架，空位中央写出替代文字，离开视口才收起", async () => {
    let clock = 0;
    vi.spyOn(performance, "now").mockImplementation(() => clock);
    const fails: ((error: Error) => void)[] = [];
    mount(
      parseHtml(
        '<p>前</p><p><a href="https://x.io"><img src="https://i.imgur.com/slow.png" alt="横幅" width="1000" height="250"></a></p><p><img src="https://i.imgur.com/slow-2.png" alt="地图预览" width="800" height="400"></p><p>后</p>',
      ),
      "body",
      () => new Promise((_, reject) => fails.push(reject)),
    );
    await scrollAllIntoView();
    const [banner, picture] = [...document.querySelectorAll<HTMLElement>("[data-reserved]")];
    // 还在取的时候只有骨架，不写字
    expect([banner.textContent, picture.textContent]).toEqual(["", ""]);
    clock = HOLD_FAILED_AFTER_MS;
    await act(async () => {
      for (const fail of fails) fail(new Error("连不上"));
    });
    for (let i = 0; i < 5; i++) await settle();
    expect([...document.querySelectorAll("[data-reserved]")]).toEqual([banner, picture]);
    expect(banner.hasAttribute("data-failed")).toBe(true);
    expect(banner.hasAttribute("data-ready")).toBe(false);
    expect([banner.style.width, banner.style.aspectRatio]).toEqual(["640px", "640 / 160"]);
    // 链接里的替代文字写在留着的空位里，仍是这个链接的文字，点得到
    expect(banner.textContent).toBe("横幅");
    expect(document.querySelector("a")?.textContent).toBe("横幅");
    expect(picture.textContent).toBe("地图预览");

    await crossViewport(false);
    expect(document.querySelector("[data-reserved]")).toBeNull();
    expect(document.querySelector("a")?.textContent).toBe("横幅");
    // 不在链接里的图收起后与名单外的图一样不留痕迹
    expect(document.body.textContent).not.toContain("地图预览");
  });

  it("空节点树：只有一个空容器", () => {
    const container = mount([]);
    expect(container.firstElementChild?.childElementCount).toBe(0);
  });
});
