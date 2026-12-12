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
