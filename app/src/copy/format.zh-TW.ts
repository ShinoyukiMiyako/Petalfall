// 时长与相对时间的繁体中文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./format.zh-CN";

export const DURATION_COPY = {
  minutes: (minutes) => `${minutes} 分鐘`,
  hours: (hours) => `${hours} 小時`,
  hoursMinutes: (hours, minutes) => `${hours} 小時 ${minutes} 分鐘`,
} satisfies Copy<typeof zh.DURATION_COPY>;

export const RELATIVE_COPY = {
  never: "從未遊玩",
  seconds: (n) => `${n} 秒前`,
  minutes: (n) => `${n} 分鐘前`,
  hours: (n) => `${n} 小時前`,
  yesterday: "昨天",
  days: (n) => `${n} 天前`,
  months: (n) => `${n} 個月前`,
  years: (n) => `${n} 年前`,
} satisfies Copy<typeof zh.RELATIVE_COPY>;
