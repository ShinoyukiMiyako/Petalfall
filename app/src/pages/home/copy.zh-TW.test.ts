import { expect, it } from "vitest";
import { HOME_COPY, greeting } from "./copy";

it("问候按钟点分段，中午与下午同说午安", () => {
  const at = (h: number) => greeting(new Date(2026, 9, 30, h));
  expect([4, 5, 11, 14, 18].map(at)).toEqual(["夜深了", "早安", "午安", "午安", "晚安"]);
});

it("日期行写月日与星期", () => {
  expect(HOME_COPY.dateLine(new Date(2026, 9, 30))).toBe("10月30日 · 星期五");
  expect(HOME_COPY.dayLabel(10, 30, 4)).toBe("10月30日 · 週五");
});

it("问候卡的下载行把暂停着的单列", () => {
  expect(HOME_COPY.downloads(1, 2)).toBe("1 個下載中，2 個已暫停");
  expect(HOME_COPY.downloads(0, 2)).toBe("2 個下載已暫停");
});
