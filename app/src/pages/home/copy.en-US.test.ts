import { expect, it } from "vitest";
import { HOME_COPY, downloadsLine, greeting } from "./copy";

it("问候按钟点分段：中午那一段横跨正午，用不分时段的 Hello", () => {
  const at = (h: number) => greeting(new Date(2026, 9, 30, h));
  expect([4, 5, 11, 14, 18].map(at)).toEqual(["It's late", "Good morning", "Hello", "Good afternoon", "Good evening"]);
});

it("日期按英文次序写，星期与月份取对下标", () => {
  expect(HOME_COPY.dateLine(new Date(2026, 9, 30))).toBe("Friday, October 30");
  expect(HOME_COPY.dateLine(new Date(2026, 10, 1))).toBe("Sunday, November 1");
  expect(HOME_COPY.dayLabel(9, 7, 0)).toBe("Mon, Sep 7");
});

it("近 7 天花期窄日位的星期只写首字母，今天也写星期的首字母", () => {
  expect([0, 1, 2, 3, 4, 5, 6].map((weekday) => HOME_COPY.weekBloomDayShort(weekday, false))).toEqual(["M", "T", "W", "T", "F", "S", "S"]);
  expect(HOME_COPY.weekBloomDayShort(2, true)).toBe("W");
});

it("问候卡的下载行：各段用逗号接起来，名词按单复数取词", () => {
  const counts = { downloading: 0, local: 0, paused: 0, queued: 0 };
  expect(downloadsLine({ ...counts, downloading: 3 })).toBe("3 downloading");
  expect(downloadsLine({ ...counts, downloading: 2, paused: 1, queued: 1 })).toBe("2 downloading, 1 paused, 1 queued");
  expect([downloadsLine({ ...counts, paused: 1 }), downloadsLine({ ...counts, paused: 2, queued: 1 })]).toEqual(["1 paused download", "2 paused downloads, 1 queued"]);
  expect([downloadsLine({ ...counts, local: 1 }), downloadsLine({ ...counts, local: 2 })]).toEqual(["1 task in progress", "2 tasks in progress"]);
});

it("连不上的服务器：上次在线的人数与 online 之间不换行", () => {
  expect(HOME_COPY.lastOnline("1 month ago", 9)).toBe("9\u00a0online 1 month ago");
});
