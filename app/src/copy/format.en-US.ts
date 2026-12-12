// 时长与相对时间的英文译表。时长用不分单复数的缩写：它常嵌在句子和窄卡片里，写全称太长。
// 相对时间按句中写法给小写（yesterday），接在「Updated」「Added」这类词后面不用再改；never 只单独出现，首字母大写。

import type { Copy } from "../lib/i18n";
import type * as zh from "./format.zh-CN";

const ago = (n: number, unit: string) => `${n} ${n === 1 ? unit : `${unit}s`} ago`;

export const DURATION_COPY = {
  minutes: (minutes) => `${minutes} min`,
  hours: (hours) => `${hours} hr`,
  hoursMinutes: (hours, minutes) => `${hours} hr ${minutes} min`,
} satisfies Copy<typeof zh.DURATION_COPY>;

export const RELATIVE_COPY = {
  never: "Never played",
  seconds: (n) => ago(n, "second"),
  minutes: (n) => ago(n, "minute"),
  hours: (n) => ago(n, "hour"),
  yesterday: "yesterday",
  days: (n) => ago(n, "day"),
  months: (n) => ago(n, "month"),
  years: (n) => ago(n, "year"),
} satisfies Copy<typeof zh.RELATIVE_COPY>;
