// 通用组件自带文字的英文译表。

import { formatPlaytime } from "../domain/format";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const CONTROL_COPY = {
  cancel: "Cancel",
  close: "Close",
  more: "More actions",
  copy: "Copy",
  copied: "Copied",
  clear: "Clear",
  search: "Search",
  // 英文后缀与标签之间要空一格
  optional: " (optional)",
  closeBanner: "Dismiss",
  closeToast: "Dismiss notification",
  toastActionBlocked: "Finish or close the open dialog first",
} satisfies Copy<typeof zh.CONTROL_COPY>;

export const SELECT_COPY = {
  placeholder: "Select",
  empty: "No matches",
  filterLabel: "Filter options",
  filterPlaceholder: "Filter",
} satisfies Copy<typeof zh.SELECT_COPY>;

export const READOUT_COPY = {
  vanilla: "Vanilla",
  loaderUnrecognized: "Unknown",
  segment: (label, count) => `${label}, ${count}`,
  stat: (label, amount) => `${label}: ${amount}`,
  statDelta: (label, amount, delta) => `${label}: ${amount}, ${delta}`,
  ringEmpty: "No progress to show",
  ringEmptyName: (label, empty) => `${label}: ${empty}`,
} satisfies Copy<typeof zh.READOUT_COPY>;

export const MEMORY_COPY = {
  // 百分数放在定宽、右对齐的槽里，前面会空出一截：放在冒号后面，不夹在词与词之间
  shareLead: "Share of physical memory: ",
  shareTail: (total) => `% (${total} total)`,
  overHalf: "That's over half of physical memory. The system and browser may stutter if memory runs low",
} satisfies Copy<typeof zh.MEMORY_COPY>;

const WEEKDAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] as const;
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"] as const;

export const CALENDAR_COPY = {
  weekdays: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
  weekdayNames: WEEKDAY_NAMES,
  grid: (year, month) => `Playtime calendar, ${MONTHS[month - 1]} ${year}`,
  noRecord: "no record",
  notPlayed: "not played",
  played: (minutes) => `played ${formatPlaytime(minutes)}`,
  day: (month, day, weekday, play) => `${WEEKDAY_NAMES[weekday]}, ${MONTHS[month - 1]} ${day}: ${play}`,
  today: (month, day, weekday, play) => `Today, ${WEEKDAY_NAMES[weekday]}, ${MONTHS[month - 1]} ${day}: ${play}`,
  less: "Less",
  more: "More",
  levelUnder: (max) => `Less than ${formatPlaytime(max)}`,
  levelBetween: (min, max) => `${formatPlaytime(min)} to ${formatPlaytime(max)}`,
  levelFrom: (min) => `${formatPlaytime(min)} or more`,
} satisfies Copy<typeof zh.CALENDAR_COPY>;

export const LOG_COPY = {
  level: { all: "All", warn: "Warnings and above", error: "Errors" },
  source: { all: "All sources", launcher: APP_NAME_EN, game: "Game" },
  copy: "Copy displayed lines",
  copied: (lines) => `Copied ${lines} ${lines === 1 ? "line" : "lines"}`,
  openFolder: "Open game log folder",
  openFile: "Open log file",
  wrap: "Wrap lines",
  region: "Log output",
  omitted: (lines) => ({ lead: "Omitted ", tail: ` earlier ${lines === 1 ? "line" : "lines"}` }),
  newErrors: (count) => `${count} new ${count === 1 ? "error" : "errors"}`,
  jumpToLatest: "Jump to latest",
  search: "Search log",
  matchCount: (current, total) => `${current}/${total}`,
  matchStatus: (current, total) => `Match ${current} of ${total}`,
  noMatches: "No results",
  prevMatch: "Previous match",
  nextMatch: "Next match",
} satisfies Copy<typeof zh.LOG_COPY>;
