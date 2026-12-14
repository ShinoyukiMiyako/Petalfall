// 主页文案的繁体中文译表。

import { formatCount, formatPlaytime } from "../../domain/format";
import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";
import { mondayIndex } from "./weekday";

export const WEEKDAY_CHAR = ["一", "二", "三", "四", "五", "六", "日"] as const satisfies Copy<typeof zh.WEEKDAY_CHAR>;

export const GREETING = {
  lateNight: "夜深了",
  morning: "早安",
  noon: "午安",
  afternoon: "午安",
  evening: "晚安",
} satisfies Copy<typeof zh.GREETING>;

export const HOME_COPY = {
  // ---- 问候卡
  dateLine: (date: Date) => `${date.getMonth() + 1}月${date.getDate()}日 · 星期${WEEKDAY_CHAR[mondayIndex(date)]}`,
  greetingComma: "，",
  noAccount: "尚未登入帳號",
  addAccount: "新增帳號",
  manageAccount: "管理帳號",
  downloads: {
    downloading: (n: number) => `${n} 個下載中`,
    running: (n: number) => `${n} 個任務進行中`,
    paused: (n: number) => `${n} 個已暫停`,
    pausedOnly: (n: number) => `${n} 個下載已暫停`,
    queued: (n: number) => `${n} 個排隊中`,
    separator: "，",
  },
  downloadsProgress: "下載總進度",
  today: "今天",
  todayNone: "尚未開始",
  streak: "連續遊玩",
  days: (n: number) => `${n} 天`,

  // ---- 继续游玩
  continueTag: "繼續遊玩",
  lastPlayed: (relative: string) => `上次遊玩 ${relative}`,
  neverPlayed: "尚未遊玩",
  lastPlayedUnknown: "無法讀取上次遊玩時間",
  switchInstance: "換一個",
  switchCurrent: "目前",
  allInstances: "全部實例",
  modCount: (n: number) => `${n} 個模組`,
  modpack: (name: string, version: string | null) => (version === null ? name : `${name} ${version}`),
  playtime: (minutes: number) => `累計 ${formatPlaytime(minutes)}`,
  playtimeUnknown: "無法讀取累計遊玩時間",
  world: (name: string) => `存檔「${name}」`,
  details: "實例詳細資訊",
  continueEmptyTitle: "尚無可繼續的實例",
  continueEmptyBody: "請建立實例，或在探索頁匯入整合包。",
  createInstance: "建立實例",
  importModpack: "匯入整合包",
  retry: "重試",

  // ---- 最近游玩
  recentTitle: "最近遊玩",
  recentHint: "點選卡片可檢視詳細資訊，點選右下角可直接啟動遊戲",
  openInstance: (name: string) => `開啟「${name}」`,
  recentMeta: (relative: string, loader: string) => `${relative} · ${loader}`,
  packHint: (label: string, hint: string) => `${label}：${hint}`,

  // ---- 游玩日历
  calendarTitle: "遊玩日曆",
  calendarSubtitle: (year: number, month: number, playedDays: number, minutes: number) =>
    `${year}年${month}月 · ${playedDays} 天 · 共 ${formatPlaytime(minutes)}`,
  prevMonth: "上個月",
  nextMonth: "下個月",
  dayLabel: (month: number, day: number, weekday: number) => `${month}月${day}日 · 週${WEEKDAY_CHAR[weekday]}`,
  dayNoPlay: "當天未遊玩",
  dayDeleted: "當天遊玩的實例已被刪除",
  noRecords: "尚無遊玩記錄",
  statsError: "無法讀取遊玩記錄",

  // ---- 游玩洞察
  insightsTitle: "遊玩洞察",
  insightsSubtitle: "近 7 天的節奏",
  week: "近 7 天",
  hours: "小時",
  dayUnit: (_n: number) => "天",
  weekDelta: (percent: number) => `較前 7 天 ${percent >= 0 ? "+" : ""}${percent}%`,
  weekNoPrevious: "前 7 天無記錄",
  streakWeek: "已滿一週",
  streakKeep: "繼續保持",
  topLoader: "常用載入器",
  topLoaderShare: (percent: number) => `近 30 天佔 ${percent}%`,
  topLoaderUnknown: "未知",
  none: "尚無",
  total: "累計遊玩時間",
  totalUnknown: "未知",
  instanceCount: (n: number) => `${n} 個實例`,
  weekBloomLabel: "近 7 天每日遊玩時間",
  weekBloomToday: "今",

  // ---- 资讯
  newsTitle: "最新消息",
  newsSubtitle: "遊戲更新與官方活動",
  offline: "離線中",
  withOffline: (subtitle: string) => `${subtitle} · 離線中`,
  newsError: "暫時無法取得最新消息",
  launcherNewsError: (reason: string) => `暫時無法取得${APP_NAME_ZH_TW}的最新消息：${reason}`,
  newsNeedsNetwork: "連上網路後才能取得",
  newsEmpty: "目前沒有新消息",
  newsOpen: (name: string) => `開啟「${name}」`,
  newsCreate: (version: string) => `以 ${version} 建立實例`,
  close: "關閉",

  // ---- 固定的服务器
  serversTitle: "釘選的伺服器",
  serversSubtitle: (n: number) => `${n} 個 · 線上人數與延遲`,
  serversSubtitleEmpty: "將常用的伺服器釘選在此處",
  serversOffline: (subtitle: string) => `${subtitle} · 本機離線`,
  pinServer: "釘選伺服器",
  allPinned: "所有伺服器都已釘選",
  pickAll: (n: number) => `全部 ${n} 台伺服器…`,
  pickerTitle: "釘選伺服器",
  pickerSubtitle: "從遊戲的多人伺服器清單中選擇，點選即可釘選到首頁",
  pickerPin: (name: string) => `釘選 ${name}`,
  knownLoading: "正在讀取伺服器清單…",
  knownError: "無法讀取伺服器清單",
  knownEmpty: "多人伺服器清單中沒有伺服器",
  enterAddress: "輸入位址…",
  addressTitle: "輸入伺服器位址",
  addressNameLabel: "名稱",
  addressNameHint: "留空時顯示位址",
  addressLabel: "位址",
  addressPlaceholder: "play.example.org:25565",
  addressRequired: "請輸入伺服器位址",
  pinAction: "釘選",
  cancel: "取消",
  serversEmptyTitle: "尚未釘選伺服器",
  serversEmptyBody: "請點選右上角的加號，從伺服器清單中選擇或輸入位址。",
  pinnedError: "無法讀取釘選的伺服器",
  pingError: (reason: string) => `無法測量延遲：${reason}`,
  online: (online: number, max: number) => `線上 ${formatCount(online)}/${formatCount(max)}`,
  lastOnline: (relative: string, online: number) => `${relative}有 ${formatCount(online)} 人在線上`,
  latency: (ms: number) => `${ms} ms`,
  unreachable: "無法連線",
  pinging: "測速中",
  copyAddress: "複製位址",
  copied: "已複製",
  unpin: "取消釘選",
  serverMore: (name: string) => `${name} 的更多動作`,
  join: "加入",
  joinRunning: (instance: string) => `「${instance}」正在執行`,
  joinLaunching: (instance: string) => `「${instance}」正在啟動`,
  joinBackingUp: (instance: string) => `「${instance}」正在處理存檔，完成後才能加入`,
  joinInherited: (instance: string, user: string) => `實例「${user}」正在使用「${instance}」，結束後才能加入`,
  joinPickerLabel: (server: string) => `選擇用來加入「${server}」的實例`,
  joinPickerTitle: "選擇用來加入的實例",
  joinVersion: (mcVersion: string, loader: string | null) => (loader === null ? mcVersion : `${mcVersion} ${loader}`),
  joinVersionInline: (version: string) => `· ${version}`,
  rememberChoice: "記住此選擇",
  joinServer: "加入伺服器",
  switchJoinInstance: "更換用來加入的實例",
  rechooseJoinInstance: "重新選擇實例",
  joinInstanceGone: "原實例已不存在",
  forgetJoinInstance: "不再記住實例",
  joinEmptyTitle: "尚無可加入伺服器的實例",
  joinEmptyBody: "請建立 1.6 或更新版本的實例後再加入。",
  saveJoinError: "用來加入的實例未儲存",

  // ---- 共用
  worldsError: "無法讀取存檔清單",
} satisfies Copy<typeof zh.HOME_COPY>;

export const NEWS_TAG_LABEL = {
  release: "正式版",
  snapshot: "快照",
  event: "活動",
  launcher: APP_NAME_ZH_TW,
} satisfies Copy<typeof zh.NEWS_TAG_LABEL>;
