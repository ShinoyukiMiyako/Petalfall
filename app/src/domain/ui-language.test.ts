// 哪些语言有译文，没有译文的语言落回什么。
import { expect, it } from "vitest";
import { isTranslated, OFFERED_LANGUAGES, textLanguage } from "./ui-language";

it("有译文的语言原样返回，English 与繁體中文还没有译文，落回中文", () => {
  expect(textLanguage("zh-CN")).toBe("zh-CN");
  expect(textLanguage("en-US")).toBe("zh-CN");
  expect(textLanguage("zh-TW")).toBe("zh-CN");
});

it("界面上可选的只有译文已放开的语言", () => {
  expect(OFFERED_LANGUAGES).toEqual(["zh-CN"]);
  expect(isTranslated("zh-CN")).toBe(true);
  expect(isTranslated("en-US")).toBe(false);
  expect(isTranslated("zh-TW")).toBe(false);
});
