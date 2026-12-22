// 通用组件自带文字的繁体中文译表。

import { formatPlaytime } from "../domain/format";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const CONTROL_COPY = {
  cancel: "取消",
  close: "關閉",
  more: "更多動作",
  copy: "複製",
  copied: "已複製",
  clear: "清除",
  search: "搜尋",
  optional: "（選填）",
  closeBanner: "關閉提示",
  closeToast: "關閉通知",
  toastActionBlocked: "請先完成或關閉目前的對話方塊",
} satisfies Copy<typeof zh.CONTROL_COPY>;

export const SELECT_COPY = {
  placeholder: "選擇",
  empty: "沒有相符的項目",
  filterLabel: "篩選選項",
  filterPlaceholder: "篩選",
} satisfies Copy<typeof zh.SELECT_COPY>;

export const READOUT_COPY = {
  vanilla: "原版",
  loaderUnrecognized: "未辨識",
  segment: (label, count) => `${label}，${count} 個`,
  stat: (label, amount) => `${label} ${amount}`,
  statDelta: (label, amount, delta) => `${label} ${amount}，${delta}`,
  ringEmpty: "目前沒有進度",
  ringEmptyName: (label, empty) => `${label}：${empty}`,
} satisfies Copy<typeof zh.READOUT_COPY>;

export const MEMORY_COPY = {
  shareLead: "佔系統記憶體 ",
  shareTail: (total) => `%（共 ${total}）`,
  overHalf: "超過實體記憶體的一半，系統與瀏覽器可能因記憶體不足而卡頓",
} satisfies Copy<typeof zh.MEMORY_COPY>;

const WEEKDAYS = ["一", "二", "三", "四", "五", "六", "日"] as const;

export const CALENDAR_COPY = {
  weekdays: WEEKDAYS,
  weekdayNames: ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"],
  grid: (year, month) => `${year} 年 ${month} 月遊玩日曆`,
  noRecord: "無記錄",
  notPlayed: "未遊玩",
  played: (minutes) => `遊玩 ${formatPlaytime(minutes)}`,
  day: (month, day, weekday, play) => `${month}月${day}日 週${WEEKDAYS[weekday]}，${play}`,
  today: (month, day, weekday, play) => `${month}月${day}日 週${WEEKDAYS[weekday]}，${play}，今天`,
  less: "少",
  more: "多",
  levelUnder: (max) => `不到 ${formatPlaytime(max)}`,
  levelBetween: (min, max) => `${formatPlaytime(min)}至 ${formatPlaytime(max)}`,
  levelFrom: (min) => `${formatPlaytime(min)}以上`,
} satisfies Copy<typeof zh.CALENDAR_COPY>;

export const LOG_COPY = {
  level: { all: "全部", warn: "警告及以上", error: "錯誤" },
  source: { all: "全部來源", launcher: APP_NAME_ZH_TW, game: "遊戲" },
  copy: "複製目前顯示的記錄",
  copied: (lines) => `已複製 ${lines} 行`,
  openFolder: "開啟遊戲記錄檔資料夾",
  openFile: "開啟記錄檔",
  wrap: "自動換行",
  region: "記錄輸出",
  omitted: (_lines) => ({ lead: "較早的 ", tail: " 行已省略" }),
  newErrors: (count) => `新增 ${count} 個錯誤`,
  jumpToLatest: "跳至最新",
  search: "搜尋記錄",
  matchCount: (current, total) => `${current}/${total}`,
  matchStatus: (current, total) => `第 ${current} 處，共 ${total} 處`,
  noMatches: "無結果",
  prevMatch: "上一處",
  nextMatch: "下一處",
} satisfies Copy<typeof zh.LOG_COPY>;
