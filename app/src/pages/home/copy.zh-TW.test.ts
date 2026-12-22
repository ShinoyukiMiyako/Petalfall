import { expect, it } from "vitest";
import { HOME_COPY, downloadsLine, greeting } from "./copy";

it("问候按钟点分段，中午与下午同说午安", () => {
  const at = (h: number) => greeting(new Date(2026, 9, 30, h));
  expect([4, 5, 11, 14, 18].map(at)).toEqual(["夜深了", "早安", "午安", "午安", "晚安"]);
});

it("日期行写月日与星期", () => {
  expect(HOME_COPY.dateLine(new Date(2026, 9, 30))).toBe("10月30日 · 星期五");
  expect(HOME_COPY.dayLabel(10, 30, 4)).toBe("10月30日 · 週五");
});

it("问候卡的下载行：暂停着的与排队的单列，只有本地任务在跑时说任务进行中", () => {
  const counts = { downloading: 0, local: 0, paused: 0, queued: 0 };
  expect(downloadsLine({ ...counts, downloading: 1, paused: 2 })).toBe("1 個下載中，2 個已暫停");
  expect(downloadsLine({ ...counts, paused: 2, queued: 1 })).toBe("2 個下載已暫停，1 個排隊中");
  expect(downloadsLine({ ...counts, local: 1 })).toBe("1 個任務進行中");
});

it("連不上的伺服器：上次在線的人數一段裡不換行", () => {
  expect(HOME_COPY.lastOnline("1 個月前", 12_000)).toBe("1 個月前 1.2\u00a0萬\u00a0人在線上");
});
