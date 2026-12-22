// 主页文案的简体中文源表：只放字符串与只做插值的函数。挑句子的逻辑在 copy.ts；跨页面共用的（启动入口、动作失败标题、加载器名）仍从 copy/flows 取。

import { formatCount, formatPlaytime } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";
import type { NewsTag } from "../../state/queries/home";
import { mondayIndex } from "./weekday";

/** 周一为 0，与日历列序一致。 */
export const WEEKDAY_CHAR = ["一", "二", "三", "四", "五", "六", "日"] as const;

/** 问候语；按钟点取哪一句见 copy.ts 的 greeting。 */
export const GREETING = {
  lateNight: "夜深了",
  morning: "早上好",
  noon: "中午好",
  afternoon: "下午好",
  evening: "晚上好",
} as const;

export const HOME_COPY = {
  // ---- 问候卡
  dateLine: (date: Date) => `${date.getMonth() + 1}月${date.getDate()}日 · 星期${WEEKDAY_CHAR[mondayIndex(date)]}`,
  greetingComma: "，",
  noAccount: "尚未登录账户",
  addAccount: "添加账户",
  manageAccount: "管理账户",
  /** 问候卡下载行的各段；哪几段出现、怎么拼见 copy.ts 的 downloadsLine。 */
  downloads: {
    downloading: (n: number) => `${n} 个下载中`,
    /** 没有下载在跑、只有备份与导出这类本地任务在跑时。 */
    running: (n: number) => `${n} 个任务进行中`,
    paused: (n: number) => `${n} 个已暂停`,
    /** 前面没有在跑的一段时，暂停着的要说出是下载。 */
    pausedOnly: (n: number) => `${n} 个下载已暂停`,
    queued: (n: number) => `${n} 个排队`,
    separator: "，",
  },
  downloadsProgress: "下载总进度",
  today: "今天",
  todayNone: "尚未开始",
  todayStreak: (n: number) => `今天 · 连续 ${n} 天`,
  /** 格子放不下 todayStreak 时的写法。 */
  todayStreakShort: (n: number) => `今天 · ${n} 天`,
  streak: "连续游玩",
  days: (n: number) => `${n} 天`,
  totalHours: (hours: number) => `${formatCount(hours)} 小时`,
  totalPlayed: "累计游玩",

  // ---- 继续游玩
  continueTag: "继续游玩",
  lastPlayed: (relative: string) => `上次 ${relative}`,
  neverPlayed: "尚未游玩",
  lastPlayedUnknown: "无法读取上次游玩时间",
  /** 游戏正在运行：大卡写在「上次 …」的位置，日历写在当天时长的位置。 */
  playing: "正在游玩",
  deckLabel: "切换实例",
  deckHint: "滚动鼠标滚轮或按方向键切换到其他实例",
  deckPosition: (index: number, total: number) => `${index}/${total}`,
  deckItem: (index: number, total: number, name: string) => `切换到「${name}」（第 ${index}/${total} 个）`,
  modCount: (n: number) => `${n} 个 Mod`,
  modpack: (name: string, version: string | null) => (version === null ? name : `${name} ${version}`),
  playtime: (minutes: number) => `累计 ${formatPlaytime(minutes)}`,
  playtimeUnknown: "无法读取累计时长",
  world: (name: string) => `存档「${name}」`,
  details: "实例详情",
  continueEmptyTitle: "暂无可继续的实例",
  continueEmptyBody: "请新建实例，或在发现页导入整合包。",
  createInstance: "新建实例",
  importModpack: "导入整合包",
  retry: "重试",
  openInstance: (name: string) => `打开「${name}」`,

  // ---- 游玩日历
  calendarTitle: "游玩日历",
  calendarSubtitle: (year: number, month: number, playedDays: number, minutes: number) =>
    `${year}年${month}月 · ${playedDays} 天 · 共 ${formatPlaytime(minutes)}`,
  prevMonth: "上个月",
  nextMonth: "下个月",
  dayLabel: (month: number, day: number, weekday: number) => `${month}月${day}日 · 周${WEEKDAY_CHAR[weekday]}`,
  dayNoPlay: "当天未游玩",
  /** 日历里跟在 playing 下面的说明。 */
  dayPlayingHint: "结束后计入时长",
  monthTopTitle: "当月常玩",
  dayDeleted: "当天游玩的实例已被删除",
  noRecords: "暂无游玩记录",
  statsError: "游玩记录读取失败",

  // ---- 游玩洞察
  insightsTitle: "游玩洞察",
  insightsSubtitle: "近 7 天的节奏",
  week: "近 7 天",
  hours: "小时",
  /** 连续天数的单位；n 是天数，译文按单复数取词。 */
  dayUnit: (_n: number) => "天",
  weekDelta: (percent: number) => `较前 7 天 ${percent >= 0 ? "+" : ""}${percent}%`,
  weekNoPrevious: "前 7 天无记录",
  streakWeek: "已满一周",
  streakKeep: "继续保持",
  topLoader: "常玩加载器",
  topLoaderShare: (percent: number) => `近 30 天占 ${percent}%`,
  topLoaderUnknown: "未知",
  none: "暂无",
  total: "累计时长",
  totalUnknown: "未知",
  instanceCount: (n: number) => `${n} 个实例`,
  weekBloomLabel: "近 7 天每日游玩时长",
  weekBloomToday: "今",
  /** 日位窄、星期放不下时的写法，只占一个字；weekday 周一为 0。 */
  weekBloomDayShort: (weekday: number, isToday: boolean) => (isToday ? "今" : WEEKDAY_CHAR[weekday]),

  // ---- 资讯
  newsTitle: "资讯",
  newsSubtitle: "游戏更新与官方活动",
  offline: "离线中",
  withOffline: (subtitle: string) => `${subtitle} · 离线中`,
  newsError: "暂时无法获取资讯",
  launcherNewsError: (reason: string) => `暂时无法获取${APP_NAME}资讯：${reason}`,
  newsNeedsNetwork: "需要联网获取",
  newsEmpty: "暂无新资讯",
  newsOpen: (name: string) => `打开「${name}」`,
  newsCreate: (version: string) => `用 ${version} 新建实例`,
  close: "关闭",

  // ---- 固定的服务器
  serversTitle: "固定的服务器",
  serversSubtitle: (n: number) => `${n} 个 · 在线人数与延迟`,
  serversSubtitleEmpty: "将常用的服务器固定在此处",
  /** 本机离线：说清是本机的问题，不是服务器都宕机了。 */
  serversOffline: (subtitle: string) => `${subtitle} · 本机离线`,
  pinServer: "固定服务器",
  allPinned: "所有服务器都已固定",
  pickAll: (n: number) => `全部 ${n} 台服务器…`,
  pickerTitle: "固定服务器",
  pickerSubtitle: "从游戏的多人服务器列表中选择，点击即可固定到主页",
  pickerPin: (name: string) => `固定 ${name}`,
  knownLoading: "正在读取服务器列表…",
  knownError: "无法读取服务器列表",
  knownEmpty: "多人游戏列表中暂无服务器",
  enterAddress: "输入地址…",
  addressTitle: "输入服务器地址",
  addressNameLabel: "名称",
  addressNameHint: "留空时显示地址",
  addressLabel: "地址",
  addressPlaceholder: "play.example.org:25565",
  addressRequired: "请输入服务器地址",
  addressDuplicate: "该地址已被其他固定的服务器使用",
  editServer: "编辑服务器…",
  editServerTitle: "编辑服务器",
  saveServer: "保存",
  moveUp: "上移",
  moveDown: "下移",
  pinAction: "固定",
  cancel: "取消",
  serversEmptyTitle: "暂无固定的服务器",
  serversEmptyBody: "请点击右上角的加号，从服务器列表中选择或输入地址。",
  pinnedError: "无法读取固定的服务器",
  pingError: (reason: string) => `无法测量延迟：${reason}`,
  online: (online: number, max: number) => `${formatCount(online)}/${formatCount(max)} 在线`,
  // 人数里的空格都不换行（「1.2 万」自己也带一个）：窄卡上折行只折在时间与人数之间，不把数字单独甩到下一行
  lastOnline: (relative: string, online: number) => `${relative} ${`${formatCount(online)} 人在线`.replaceAll(" ", "\u00a0")}`,
  latency: (ms: number) => `${ms} ms`,
  latencyLabel: (ms: number) => `延迟 ${ms} ms`,
  unreachable: "无法连接",
  pinging: "测速中",
  copyAddress: "复制地址",
  copied: "已复制",
  unpin: "取消固定",
  serverMore: (name: string) => `${name} 的更多操作`,
  join: "加入",
  joinRunning: (instance: string) => `「${instance}」正在运行`,
  joinLaunching: (instance: string) => `「${instance}」正在启动`,
  joinBackingUp: (instance: string) => `「${instance}」正在处理存档，完成后才能加入`,
  joinInherited: (instance: string, user: string) => `「${instance}」正被实例「${user}」使用，结束后才能加入`,
  joinPickerLabel: (server: string) => `选择用于加入「${server}」的实例`,
  joinPickerTitle: "选择加入用的实例",
  /** 实例选择里每项的版本小字；原版只写版本号。 */
  joinVersion: (mcVersion: string, loader: string | null) => (loader === null ? mcVersion : `${mcVersion} ${loader}`),
  /** 单选项里跟在实例名后面的版本小字。 */
  joinVersionInline: (version: string) => `· ${version}`,
  rememberChoice: "记住此选择",
  joinServer: "加入服务器",
  switchJoinInstance: "更换加入用的实例",
  rechooseJoinInstance: "重新选择实例",
  joinInstanceGone: "原实例已不存在",
  forgetJoinInstance: "不再记住实例",
  joinEmptyTitle: "暂无可加入服务器的实例",
  joinEmptyBody: "请新建 1.6 及以上版本的实例后加入。",
  /** 与外层统一错误标题的「……未保存」同一句式，和同卡固定失败的「服务器列表未保存」并列。 */
  saveJoinError: "加入用的实例未保存",

  // ---- 共用
  worldsError: "无法读取存档列表",
} as const;

export const NEWS_TAG_LABEL: Readonly<Record<NewsTag, string>> = {
  release: "正式版",
  snapshot: "快照",
  event: "活动",
  launcher: APP_NAME,
};
