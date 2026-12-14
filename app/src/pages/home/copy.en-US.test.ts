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

it("问候卡的下载行把暂停着的单列，名词按单复数取词", () => {
  expect([HOME_COPY.downloads(1, 0), HOME_COPY.downloads(3, 0)]).toEqual(["1 download", "3 downloads"]);
  expect(HOME_COPY.downloads(2, 1)).toBe("2 downloading, 1 paused");
  expect([HOME_COPY.downloads(0, 1), HOME_COPY.downloads(0, 2)]).toEqual(["1 paused download", "2 paused downloads"]);
});
