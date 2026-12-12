import { expect, it } from "vitest";
import { HOME_COPY, greeting } from "./copy";

it("问候按钟点分段：中午那一段横跨正午，用不分时段的 Hello", () => {
  const at = (h: number) => greeting(new Date(2026, 9, 30, h));
  expect([4, 5, 11, 14, 18].map(at)).toEqual(["It's late", "Good morning", "Hello", "Good afternoon", "Good evening"]);
});

it("日期按英文次序写，星期与月份取对下标", () => {
  expect(HOME_COPY.dateLine(new Date(2026, 9, 30))).toBe("Friday, October 30");
  expect(HOME_COPY.dateLine(new Date(2026, 10, 1))).toBe("Sunday, November 1");
  expect(HOME_COPY.dayLabel(9, 7, 0)).toBe("Mon, Sep 7");
});
