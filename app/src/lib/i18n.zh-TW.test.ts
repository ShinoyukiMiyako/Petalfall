import { expect, it } from "vitest";
import { activeLanguage, compareText, selectCopy } from "./i18n";

it("繁体界面选繁体译表，名称按笔画排", () => {
  expect(activeLanguage()).toBe("zh-TW");
  expect(selectCopy({ "zh-CN": { TITLE: "主页" }, "en-US": { TITLE: "Home" }, "zh-TW": { TITLE: "主頁" } })).toEqual({ TITLE: "主頁" });
  // 一、二、人、中 是 1、2、2、4 画；按拼音会排成 二、人、一、中
  expect(["中", "人", "一", "二"].sort(compareText)).toEqual(["一", "二", "人", "中"]);
});
