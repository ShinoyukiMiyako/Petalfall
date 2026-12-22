import { describe, expect, it } from "vitest";
import { type DownloadCounts, HOME_COPY, downloadsLine, greeting, mondayIndex } from "./copy";

const at = (h: number, m = 0) => new Date(2026, 9, 30, h, m);

describe("问候与日期行", () => {
  it("问候按钟点分段，边界钟点归后一段", () => {
    expect([at(0), at(4, 59), at(5), at(10, 59), at(11), at(13, 59), at(14), at(17, 59), at(18), at(23, 59)].map(greeting)).toEqual([
      "夜深了",
      "夜深了",
      "早上好",
      "早上好",
      "中午好",
      "中午好",
      "下午好",
      "下午好",
      "晚上好",
      "晚上好",
    ]);
  });

  it("日期行写月日与星期，周一为一周之首", () => {
    expect(HOME_COPY.dateLine(new Date(2026, 9, 30))).toBe("10月30日 · 星期五");
    expect(HOME_COPY.dateLine(new Date(2026, 10, 1))).toBe("11月1日 · 星期日");
    expect(mondayIndex(new Date(2026, 10, 2))).toBe(0);
  });

  it("环比与服务器人数的写法", () => {
    expect(HOME_COPY.weekDelta(12)).toBe("较前 7 天 +12%");
    expect(HOME_COPY.weekDelta(0)).toBe("较前 7 天 +0%");
    expect(HOME_COPY.weekDelta(-8)).toBe("较前 7 天 -8%");
    expect(HOME_COPY.online(25_000, 200_000)).toBe("2.5 万/20 万 在线");
    // 人数一段里的空格不换行，窄卡上数字不会单独掉到下一行
    expect(HOME_COPY.lastOnline("1 个月前", 9)).toBe("1 个月前 9\u00a0人在线");
    expect(HOME_COPY.lastOnline("昨天", 12_000)).toBe("昨天 1.2\u00a0万\u00a0人在线");
    expect(HOME_COPY.calendarSubtitle(2026, 10, 18, 2480)).toBe("2026年10月 · 18 天 · 共 41 小时 20 分钟");
  });

});

describe("问候卡的下载行", () => {
  const counts = (c: Partial<DownloadCounts>): DownloadCounts => ({ downloading: 0, local: 0, paused: 0, queued: 0, ...c });

  it("下载中只数在跑的下载类任务，暂停着的与排队的各自单列，为 0 的一段不写", () => {
    expect(downloadsLine(counts({ downloading: 2 }))).toBe("2 个下载中");
    expect(downloadsLine(counts({ downloading: 1, paused: 2 }))).toBe("1 个下载中，2 个已暂停");
    expect(downloadsLine(counts({ downloading: 1, queued: 3 }))).toBe("1 个下载中，3 个排队");
    expect(downloadsLine(counts({ downloading: 1, paused: 1, queued: 1 }))).toBe("1 个下载中，1 个已暂停，1 个排队");
  });

  it("开始了的全都暂停着：说下载已暂停，排队的另计，不算进下载中", () => {
    expect(downloadsLine(counts({ paused: 2 }))).toBe("2 个下载已暂停");
    expect(downloadsLine(counts({ paused: 1, queued: 2 }))).toBe("1 个下载已暂停，2 个排队");
  });

  it("只有本地任务在跑：说任务进行中，不说成下载；有下载在跑时本地任务不另写", () => {
    expect(downloadsLine(counts({ local: 1 }))).toBe("1 个任务进行中");
    expect(downloadsLine(counts({ local: 1, paused: 1 }))).toBe("1 个任务进行中，1 个已暂停");
    expect(downloadsLine(counts({ local: 2, queued: 1 }))).toBe("2 个任务进行中，1 个排队");
    expect(downloadsLine(counts({ downloading: 1, local: 1 }))).toBe("1 个下载中");
  });

  it("只有排队的：只写排队的个数；一个活动任务都没有是调用方的错", () => {
    expect(downloadsLine(counts({ queued: 2 }))).toBe("2 个排队");
    expect(() => downloadsLine(counts({}))).toThrow();
  });
});
