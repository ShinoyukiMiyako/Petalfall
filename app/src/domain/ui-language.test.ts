// 哪些语言有译文，界面上可选哪些。
import { expect, it } from "vitest";
import { isTranslated, OFFERED_LANGUAGES, textLanguage } from "./ui-language";

it("三种语言都有译文，界面按选的那种显示", () => {
  expect(textLanguage("zh-CN")).toBe("zh-CN");
  expect(textLanguage("en-US")).toBe("en-US");
  expect(textLanguage("zh-TW")).toBe("zh-TW");
});

it("界面上可选的只有译文已放开的语言", () => {
  expect(OFFERED_LANGUAGES).toEqual(["zh-CN", "en-US", "zh-TW"]);
  expect(OFFERED_LANGUAGES.every(isTranslated)).toBe(true);
});
