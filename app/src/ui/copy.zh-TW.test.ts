import { expect, it } from "vitest";
import { calendarDayLabel } from "./CalendarHeatmap";
import { CALENDAR_COPY } from "./copy";
import { memoryShare } from "./MemorySlider";

it("日格的读屏名、图例的时长范围与占用说明用台湾用语", () => {
  expect([CALENDAR_COPY.levelUnder(60), CALENDAR_COPY.levelBetween(120, 200), CALENDAR_COPY.levelFrom(200)]).toEqual(["不到 1 小時", "2 小時至 3 小時 20 分鐘", "3 小時 20 分鐘以上"]);
  expect(calendarDayLabel("2026-10-30", 135, true)).toBe("10月30日 週五，遊玩 2 小時 15 分鐘，今天");
  expect(calendarDayLabel("2026-10-29", 0, false)).toBe("10月29日 週四，未遊玩");
  expect(calendarDayLabel("2026-10-31", undefined, false)).toBe("10月31日 週六，無記錄");
  expect(memoryShare(8192, 32768)).toEqual({ lead: "佔系統記憶體 ", percent: "25", tail: "%（共 32 GB）" });
});
