// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { SearchEntry, ZhName } from "../../state/queries/discover";
import { render, stubMatchMedia, stubResizeObserver, type ResizeObserverStub } from "../../test/dom";
import { clearIconPaletteCache } from "../../ui/icon-backdrop";
import { RemoteImageProvider } from "../../ui/remote-image";
import styles from "./discover.module.css";
import { entry } from "./fixtures";
import { ResultCard } from "./ResultCard";
import * as zhNames from "./zh-names";

function zhName(zh: string, en: string | null): ZhName {
  return { kind: "mod", mcmod_id: 2021, zh, en, mcmod_url: "https://www.mcmod.cn/class/2021.html" };
}

const CREATE = entry("LNytGWDc", { title: "Create", zh_name: zhName("机械动力", "Create") });

function mount(hit: SearchEntry): HTMLElement {
  render(<ResultCard entry={hit} installed={0} now={Date.parse("2026-12-01T00:00:00Z")} onOpen={() => undefined} />);
  const card = document.querySelector<HTMLElement>('[role="button"]');
  if (card === null) throw new Error("结果卡没有渲染成按钮");
  return card;
}

function titleRow(card: HTMLElement): HTMLElement {
  const row = card.querySelector<HTMLElement>(`.${styles.cardName}`);
  if (row === null) throw new Error("结果卡没有标题行");
  return row;
}

/** 标题行里的各段文字：直接写在行里的文字与行内的元素各算一段。 */
const titleParts = (card: HTMLElement) => [...titleRow(card).childNodes].map((node) => node.textContent);

/** 正文各行的类名：有没有中文名都是这四行，原名不另起一行。 */
function bodyRows(card: HTMLElement): string[] {
  const body = card.querySelector(`.${styles.cardBody}`);
  if (body === null) throw new Error("结果卡没有正文");
  return [...body.children].map((row) => row.className);
}

const ROWS = [styles.cardName, styles.cardAuthor, styles.cardSummary, styles.cardFoot];

let resize: ResizeObserverStub;
let observers: { callback: IntersectionObserverCallback; targets: Element[] }[];

beforeEach(() => {
  stubMatchMedia(false);
  stubCanvas();
  resize = stubResizeObserver();
  observers = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      private item: (typeof observers)[number];
      constructor(callback: IntersectionObserverCallback) {
        this.item = { callback, targets: [] };
        observers.push(this.item);
      }
      observe(el: Element) {
        this.item.targets.push(el);
      }
      disconnect() {
        this.item.targets = [];
      }
    },
  );
  vi.stubGlobal("fetch", vi.fn(async (url: string) => ({ ok: true, status: 200, blob: async () => new Blob([url]) })));
  vi.stubGlobal("createImageBitmap", vi.fn(async () => ({ width: 64, height: 64, close: vi.fn() })));
});

afterEach(() => {
  clearIconPaletteCache();
  vi.unstubAllGlobals();
});

describe("结果卡：中文名", () => {
  it("有中文名时中文名作标题，平台上的原名跟在同一行后面；无障碍名称是中文名带原名", () => {
    const card = mount(CREATE);
    expect(titleParts(card)).toEqual(["机械动力", "Create"]);
    const en = titleRow(card).querySelector(`.${styles.cardNameEn}`);
    expect(en === null ? null : en.textContent).toBe("Create");
    expect(bodyRows(card)).toEqual(ROWS);
    expect(card.getAttribute("aria-label")).toBe("机械动力（Create），查看详情");
  });

  it("跟在后面的是平台上的原名：对照表没有英文名时照样写出原名", () => {
    const card = mount(entry("Vxg4aMqL", { title: "Applied Energistics 2", zh_name: zhName("应用能源 2", null) }));
    expect(titleParts(card)).toEqual(["应用能源 2", "Applied Energistics 2"]);
    expect(card.getAttribute("aria-label")).toBe("应用能源 2（Applied Energistics 2），查看详情");
  });

  it("没有中文名时标题照旧是原名，不另带一段", () => {
    const card = mount({ ...CREATE, zh_name: null });
    expect(titleParts(card)).toEqual(["Create"]);
    expect(card.querySelector(`.${styles.cardNameEn}`)).toBeNull();
    expect(bodyRows(card)).toEqual(ROWS);
    expect(card.getAttribute("aria-label")).toBe("Create，查看详情");
  });

  it("界面文案不是简体中文时有中文名也显示原名", () => {
    vi.spyOn(zhNames, "showsZhName").mockReturnValue(false);
    const card = mount(CREATE);
    expect(titleParts(card)).toEqual(["Create"]);
    expect(card.querySelector(`.${styles.cardNameEn}`)).toBeNull();
    expect(card.getAttribute("aria-label")).toBe("Create，查看详情");
  });
});

describe("结果卡：底栏的加载器", () => {
  const texts = (root: Element | null, selector: string) => (root === null ? [] : [...root.querySelectorAll(selector)].map((el) => el.textContent));

  it("每个加载器圆点旁写出名称，读屏文案列出名称；排不下时的简写是第一个的名称带总数，悬停给出全部名称", () => {
    const card = mount(entry("lith", { loaders: ["fabric", "neoforge", "quilt"] }));
    const foot = card.querySelector(`.${styles.cardFoot}`);
    expect(texts(foot, `.${styles.loaderName}`)).toEqual(["Fabric", "NeoForge", "Quilt"]);
    expect([...card.querySelectorAll(`.${styles.loaderName} [data-loader]`)].map((dot) => dot.getAttribute("data-loader"))).toEqual(["fabric", "neoforge", "quilt"]);
    expect(texts(foot, `.${styles.loadersShort}`)).toEqual(["Fabric 等 3 种"]);
    expect(card.querySelector(`.${styles.loadersShort}`)?.getAttribute("title")).toBe("支持 Fabric、NeoForge、Quilt");
    expect(card.querySelector(`.${styles.cardLoaders}`)?.getAttribute("aria-label")).toBe("支持 Fabric、NeoForge、Quilt");
  });

  it("只有一个加载器时没有简写；资源包不写加载器", () => {
    const single = mount(entry("jei", { loaders: ["forge"] }));
    expect(texts(single, `.${styles.loaderName}`)).toEqual(["Forge"]);
    expect(single.querySelector(`.${styles.loadersShort}`)).toBeNull();
    document.body.replaceChildren();
    expect(mount(entry("pack", { resource_type: "resource_pack", loaders: ["fabric"] })).querySelector(`.${styles.cardLoaders}`)).toBeNull();
  });
});

describe("结果卡：顶栏画廊图与图标派生底纹", () => {
  const settle = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

  function intersectAll() {
    act(() => {
      for (const o of observers) {
        for (const target of o.targets) {
          o.callback([{ isIntersecting: true, target } as IntersectionObserverEntry], {} as IntersectionObserver);
        }
      }
    });
  }

  it.each(["mod", "shader", "resource_pack", "data_pack", "modpack"] as const)(
    "%s 有精选画廊图时放开加载 remote 形态",
    async (resourceType) => {
      const resolve = vi.fn(async (url: string) => url);
      const hit = entry(`proj-${resourceType}`, {
        resource_type: resourceType,
        gallery_url: `https://cdn.modrinth.com/data/${resourceType}/gallery.png`,
        icon_url: `https://cdn.modrinth.com/data/${resourceType}/icon.png`,
      });
      const view = render(
        <RemoteImageProvider resolve={resolve}>
          <ResultCard entry={hit} installed={1} now={Date.parse("2026-12-01T00:00:00Z")} onOpen={() => undefined} />
        </RemoteImageProvider>,
      );
      const cover = view.container.querySelector<HTMLElement>("[data-source]") as HTMLElement;
      intersectAll();
      resize.resize(cover, 280);
      await settle();
      expect(cover.dataset.source).toBe("remote");
      expect(cover.dataset.shade).toBe("bottom");
      view.unmount();
    },
  );

  it("无画廊图但有资源图标时派生 icon 底纹，不加媒体压暗；两者都缺省时显示 art", async () => {
    const resolve = vi.fn(async (url: string) => url);
    const withIcon = entry("sodium", {
      resource_type: "mod",
      gallery_url: null,
      icon_url: "https://cdn.modrinth.com/data/sodium/icon.png",
    });
    const view = render(
      <RemoteImageProvider resolve={resolve}>
        <ResultCard entry={withIcon} installed={1} now={Date.parse("2026-12-01T00:00:00Z")} onOpen={() => undefined} />
      </RemoteImageProvider>,
    );
    const cover = view.container.querySelector<HTMLElement>("[data-source]") as HTMLElement;
    intersectAll();
    resize.resize(cover, 280);
    await settle();
    expect(cover.dataset.source).toBe("icon");
    expect(cover.dataset.shade).toBeUndefined();
    view.unmount();

    const plain = entry("plain", { resource_type: "mod", gallery_url: null, icon_url: null });
    const view2 = render(
      <RemoteImageProvider resolve={resolve}>
        <ResultCard entry={plain} installed={0} now={Date.parse("2026-12-01T00:00:00Z")} onOpen={() => undefined} />
      </RemoteImageProvider>,
    );
    const cover2 = view2.container.querySelector<HTMLElement>("[data-source]") as HTMLElement;
    intersectAll();
    resize.resize(cover2, 280);
    await settle();
    expect(cover2.dataset.source).toBe("art");
    view2.unmount();
  });
});
