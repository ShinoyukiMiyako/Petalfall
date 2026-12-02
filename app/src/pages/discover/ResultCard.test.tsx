// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { textLanguage } from "../../domain/ui-language";
import type { SearchEntry, ZhName } from "../../state/queries/discover";
import { render, stubMatchMedia, stubResizeObserver } from "../../test/dom";
import styles from "./discover.module.css";
import { entry } from "./fixtures";
import { ResultCard } from "./ResultCard";
import { showsZhName } from "./zh-names";

// 界面文案目前只有简体中文：设置成别的语言 textLanguage 仍是 zh-CN，要看显示原名的那一支只能替换 hook 的结果
const zhShown = vi.hoisted(() => ({ value: true }));
vi.mock("./zh-names", async (orig) => ({ ...(await orig<typeof import("./zh-names")>()), useShowZhName: () => zhShown.value }));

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

beforeEach(() => {
  zhShown.value = true;
  stubMatchMedia(false);
  stubCanvas();
  stubResizeObserver();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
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
    zhShown.value = false;
    const card = mount(CREATE);
    expect(titleParts(card)).toEqual(["Create"]);
    expect(card.querySelector(`.${styles.cardNameEn}`)).toBeNull();
    expect(card.getAttribute("aria-label")).toBe("Create，查看详情");
  });
});

describe("什么时候用中文名作标题", () => {
  it("界面文案是简体中文、或配置还没读到时用中文名；是别的语言时用原名", () => {
    expect(showsZhName("zh-CN")).toBe(true);
    expect(showsZhName(null)).toBe(true);
    expect(showsZhName("en-US")).toBe(false);
  });

  it("English 还没有译文：设置成 English 时界面文案仍是简体中文，照样用中文名", () => {
    expect(showsZhName(textLanguage("en-US"))).toBe(true);
  });
});
