import { expect, it } from "vitest";
import { activeLanguage, compareText, selectCopy } from "./i18n";

it("英文界面选英文译表，名称按字母排、不分先大写后小写", () => {
  expect(activeLanguage()).toBe("en-US");
  expect(selectCopy({ "zh-CN": { TITLE: "主页" }, "en-US": { TITLE: "Home" }, "zh-TW": { TITLE: "主頁" } })).toEqual({ TITLE: "Home" });
  expect(["Zoo", "apple", "Banana", "cherry"].sort(compareText)).toEqual(["apple", "Banana", "cherry", "Zoo"]);
});
