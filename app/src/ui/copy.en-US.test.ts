import { expect, it } from "vitest";
import { calendarDayLabel } from "./CalendarHeatmap";
import { CALENDAR_COPY, LOG_COPY, READOUT_COPY } from "./copy";
import { memoryShare } from "./MemorySlider";
import { statLabel } from "./StatTile";

it("日格的读屏名：星期与月份写全称，没有记录、没玩、玩过各有说法，今天写在最前", () => {
  expect(calendarDayLabel("2026-10-30", 135, true)).toBe("Today, Friday, October 30: played 2 hr 15 min");
  expect(calendarDayLabel("2026-10-29", 0, false)).toBe("Thursday, October 29: not played");
  expect(calendarDayLabel("2026-11-01", undefined, false)).toBe("Sunday, November 1: no record");
});

it("日历图例写出每档的时长范围", () => {
  expect([CALENDAR_COPY.levelUnder(60), CALENDAR_COPY.levelBetween(120, 200), CALENDAR_COPY.levelFrom(200)]).toEqual(["Less than 1 hr", "2 hr to 3 hr 20 min", "3 hr 20 min or more"]);
});

it("数字的读屏名与占用说明用半角标点", () => {
  expect(statLabel("Last 7 days", "12.5", "hours", { direction: "up", text: "+18% vs. previous 7 days" })).toBe("Last 7 days: 12.5 hours, +18% vs. previous 7 days");
  expect(statLabel("Top loader", "Fabric", undefined, undefined)).toBe("Top loader: Fabric");
  expect(READOUT_COPY.segment("Fabric", 0)).toBe("Fabric, 0");
  const share = memoryShare(6144, 16384);
  expect(`${share.lead}${share.percent}${share.tail}`).toBe("Share of physical memory: 38% (16 GB total)");
});

it("日志的行数与错误数分单复数", () => {
  expect([0, 1, 2].map(LOG_COPY.copied)).toEqual(["Copied 0 lines", "Copied 1 line", "Copied 2 lines"]);
  expect([1, 3].map(LOG_COPY.newErrors)).toEqual(["1 new error", "3 new errors"]);
  const omitted = [1, 120].map((n) => `${LOG_COPY.omitted(n).lead}${n}${LOG_COPY.omitted(n).tail}`);
  expect(omitted).toEqual(["Omitted 1 earlier line", "Omitted 120 earlier lines"]);
});
