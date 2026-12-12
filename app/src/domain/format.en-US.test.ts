import { describe, expect, it } from "vitest";
import { formatCount, formatDate, formatPlaytime, formatRelative, formatRelativeLabel } from "./format";

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

describe("英文界面的格式化", () => {
  it.each([
    [0, "0"],
    [9999, "9,999"],
    [10_000, "10K"],
    [12_345, "12.3K"],
    [999_499, "999K"],
    [999_500, "1M"],
    [1_000_000, "1M"],
    [12_345_678, "12.3M"],
    [999_999_999, "1B"],
    [12_345_678_900, "12.3B"],
  ])("计数按千进位：%d -> %s", (n, text) => {
    expect(formatCount(n)).toBe(text);
  });

  it.each([
    [0, "0 min"],
    [45, "45 min"],
    [59.6, "1 hr"],
    [200, "3 hr 20 min"],
  ])("formatPlaytime(%d) -> %s", (minutes, text) => {
    expect(formatPlaytime(minutes)).toBe(text);
  });

  it.each([
    [0, "1 second ago"],
    [59 * SECOND, "59 seconds ago"],
    [MINUTE, "1 minute ago"],
    [23 * HOUR, "23 hours ago"],
    [DAY, "yesterday"],
    [2 * DAY, "2 days ago"],
    [30 * DAY, "1 month ago"],
    [359 * DAY, "11 months ago"],
    [360 * DAY, "1 year ago"],
    [730 * DAY, "2 years ago"],
  ])("早 %d ms -> %s", (ago, text) => {
    const now = Date.UTC(2026, 9, 30, 12, 0, 0);
    expect(formatRelative(now - ago, now)).toBe(text);
  });

  it("单独成一格的相对时间首字母大写", () => {
    const now = Date.UTC(2026, 9, 30, 12, 0, 0);
    expect(formatRelativeLabel(now - DAY, now)).toBe("Yesterday");
    expect(formatRelativeLabel(now - 2 * DAY, now)).toBe("2 days ago");
  });

  it("从未游玩；绝对日期不经首帧流程设定也按界面语言写", () => {
    expect(formatRelative(null)).toBe("Never played");
    expect(formatDate(new Date(2026, 9, 30).getTime())).toBe("October 30, 2026");
  });
});
