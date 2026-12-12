import { expect, it } from "vitest";
import { formatCount, formatDate, formatPlaytime, formatRelative } from "./format";

const DAY = 24 * 60 * 60 * 1000;

it("繁体界面：计数用萬、億，时长、相对时间与日期用繁体", () => {
  expect(formatCount(2341)).toBe("2,341");
  expect(formatCount(98_000)).toBe("9.8 萬");
  expect(formatCount(99_999_999)).toBe("1 億");
  expect(formatPlaytime(200)).toBe("3 小時 20 分鐘");
  const now = Date.UTC(2026, 9, 30, 12, 0, 0);
  expect(formatRelative(now - 5 * 60 * 1000, now)).toBe("5 分鐘前");
  expect(formatRelative(now - 60 * DAY, now)).toBe("2 個月前");
  expect(formatRelative(null)).toBe("從未遊玩");
  expect(formatDate(new Date(2026, 9, 30).getTime())).toBe("2026年10月30日");
});
