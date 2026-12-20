// 界面语言运行期：定语言的规则、按语言选表、名称排序，以及译表形状的类型。
// 这份跑在 zh-CN 项目里；英文与繁体的选表和排序在同名的 .en-US、.zh-TW 用例里。
import { afterEach, describe, expect, expectTypeOf, it, vi } from "vitest";
import type { UiLanguage } from "../ipc/config";
import { compareText, selectCopy, type Copy, type Translation } from "./i18n";

afterEach(() => {
  vi.resetModules();
});

describe("定下界面语言", () => {
  it("定下之前读语言、选文案、比较名称都抛错", async () => {
    vi.resetModules();
    const fresh = await import("./i18n");
    expect(fresh.hasActiveLanguage()).toBe(false);
    expect(() => fresh.activeLanguage()).toThrow("界面语言还没有定下");
    expect(() => fresh.selectCopy({ "zh-CN": { A: "甲" }, "en-US": { A: "a" }, "zh-TW": { A: "甲" } })).toThrow("界面语言还没有定下");
    expect(() => fresh.compareText("a", "b")).toThrow("界面语言还没有定下");
  });

  it("只能定一次：再定成同一种无妨，定成别的抛错、原来的不变", async () => {
    vi.resetModules();
    const fresh = await import("./i18n");
    fresh.setActiveLanguage("en-US");
    expect(fresh.hasActiveLanguage()).toBe(true);
    fresh.setActiveLanguage("en-US");
    expect(() => fresh.setActiveLanguage("zh-TW")).toThrow("界面语言已经定为 en-US，不能再改成 zh-TW");
    expect(fresh.activeLanguage()).toBe("en-US");
  });
});

describe("简体中文", () => {
  it("选源表，拿到的就是源表本身", () => {
    const zh = { TITLE: "主页" };
    expect(selectCopy({ "zh-CN": zh, "en-US": { TITLE: "Home" }, "zh-TW": { TITLE: "主頁" } })).toBe(zh);
  });

  it("名称按拼音排", () => {
    expect(["中", "啊", "的", "八"].sort(compareText)).toEqual(["啊", "八", "的", "中"]);
  });
});

describe("译表的形状", () => {
  const SOURCE = {
    title: "语言",
    option: { value: "zh-CN" as UiLanguage, label: "简体中文" },
    steps: ["一", "二"],
    count: (n: number, unit?: string) => `${n}${unit ?? "个"}`,
    state: (on: boolean) => (on ? "已启用" : "已停用"),
    maybe: (on: boolean) => (on ? "有" : undefined),
    card: (name: string) => ({ heading: `「${name}」`, width: 3 }),
  } as const;
  type Table = Copy<typeof SOURCE>;

  it("单个字面量放宽为 string，取值的联合保留", () => {
    expectTypeOf<Table["title"]>().toEqualTypeOf<string>();
    expectTypeOf<Table["option"]["label"]>().toEqualTypeOf<string>();
    expectTypeOf<Table["option"]["value"]>().toEqualTypeOf<UiLanguage>();
  });

  it("元组保留长度", () => {
    expectTypeOf<Table["steps"]>().toEqualTypeOf<readonly [string, string]>();
  });

  it("函数保留参数，返回的文字放宽，可空与结构保留", () => {
    expectTypeOf<Table["count"]>().toEqualTypeOf<(n: number, unit?: string) => string>();
    expectTypeOf<Table["state"]>().toEqualTypeOf<(on: boolean) => string>();
    expectTypeOf<Table["maybe"]>().toEqualTypeOf<(on: boolean) => string | undefined>();
    expectTypeOf<ReturnType<Table["card"]>>().toEqualTypeOf<{ readonly heading: string; readonly width: number }>();
  });

  it("整套译文缺一张表就对不上源模块", () => {
    type Source = { readonly A: { readonly title: "甲" }; readonly B: "乙" };
    expectTypeOf<{ A: { title: string }; B: string }>().toExtend<Translation<Source>>();
    expectTypeOf<{ A: { title: string } }>().not.toExtend<Translation<Source>>();
    expectTypeOf<{ A: Record<string, never>; B: string }>().not.toExtend<Translation<Source>>();
  });
});
