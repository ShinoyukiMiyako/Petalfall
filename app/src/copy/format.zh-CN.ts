// 时长与相对时间的简体中文源表，由 domain/format.ts 取用。只放文字：字符串，或只做插值的函数。
// 汉字与数字之间留半角空格。

/** 累计时长。 */
export const DURATION_COPY = {
  minutes: (minutes: number) => `${minutes} 分钟`,
  hours: (hours: number) => `${hours} 小时`,
  hoursMinutes: (hours: number, minutes: number) => `${hours} 小时 ${minutes} 分钟`,
} as const;

/** 过去的时刻。 */
export const RELATIVE_COPY = {
  never: "从未游玩",
  seconds: (n: number) => `${n} 秒前`,
  minutes: (n: number) => `${n} 分钟前`,
  hours: (n: number) => `${n} 小时前`,
  yesterday: "昨天",
  days: (n: number) => `${n} 天前`,
  months: (n: number) => `${n} 个月前`,
  years: (n: number) => `${n} 年前`,
} as const;
