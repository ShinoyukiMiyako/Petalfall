// 主页文案的英文译表。

import { formatCount, formatPlaytime } from "../../domain/format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";
import { mondayIndex } from "./weekday";

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"] as const;
const WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] as const;

/** 月份的缩写取前三个字母。 */
const monthShort = (month: number) => MONTHS[month - 1].slice(0, 3);
const days = (n: number) => `${n} ${n === 1 ? "day" : "days"}`;
const downloadNoun = (n: number) => (n === 1 ? "download" : "downloads");

export const WEEKDAY_CHAR = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as const satisfies Copy<typeof zh.WEEKDAY_CHAR>;

/** 11 到 13 点横跨正午，英文没有合适的问候语，用不分时段的 Hello。 */
export const GREETING = {
  lateNight: "It's late",
  morning: "Good morning",
  noon: "Hello",
  afternoon: "Good afternoon",
  evening: "Good evening",
} satisfies Copy<typeof zh.GREETING>;

export const HOME_COPY = {
  // ---- 问候卡
  dateLine: (date: Date) => `${WEEKDAYS[mondayIndex(date)]}, ${MONTHS[date.getMonth()]} ${date.getDate()}`,
  greetingComma: ",",
  noAccount: "Not signed in",
  addAccount: "Add account",
  manageAccount: "Manage accounts",
  downloads: {
    downloading: (n: number) => `${n} downloading`,
    running: (n: number) => `${n} ${n === 1 ? "task" : "tasks"} in progress`,
    paused: (n: number) => `${n} paused`,
    pausedOnly: (n: number) => `${n} paused ${downloadNoun(n)}`,
    queued: (n: number) => `${n} queued`,
    separator: ", ",
  },
  downloadsProgress: "Overall download progress",
  today: "Today",
  todayNone: "Not yet",
  todayStreak: (n: number) => `Today · ${days(n)}`,
  todayStreakShort: (n: number) => `Today · ${n}d`,
  streak: "Streak",
  days,
  totalHours: (hours: number) => `${formatCount(hours)} ${hours === 1 ? "hr" : "hrs"}`,
  totalPlayed: "Total",

  // ---- 继续游玩
  continueTag: "Continue playing",
  lastPlayed: (relative: string) => `Last played ${relative}`,
  neverPlayed: "Not played yet",
  lastPlayedUnknown: "Couldn't read the last played time",
  playing: "Playing now",
  deckLabel: "Switch instance",
  deckHint: "Scroll or use the arrow keys to switch to another instance",
  deckPosition: (index: number, total: number) => `${index} / ${total}`,
  deckItem: (index: number, total: number, name: string) => `Switch to “${name}” (${index} of ${total})`,
  modCount: (n: number) => (n === 1 ? "1 mod" : `${n} mods`),
  modpack: (name: string, version: string | null) => (version === null ? name : `${name} ${version}`),
  playtime: (minutes: number) => `${formatPlaytime(minutes)} played`,
  playtimeUnknown: "Couldn't read total playtime",
  world: (name: string) => `World “${name}”`,
  details: "Instance details",
  continueEmptyTitle: "Nothing to continue yet",
  continueEmptyBody: "Create an instance, or import a modpack from Discover.",
  createInstance: "New instance",
  importModpack: "Import modpack",
  retry: "Retry",
  openInstance: (name: string) => `Open “${name}”`,

  // ---- 游玩日历
  calendarTitle: "Playtime calendar",
  calendarSubtitle: (year: number, month: number, playedDays: number, minutes: number) =>
    `${MONTHS[month - 1]} ${year} · ${days(playedDays)} · ${formatPlaytime(minutes)} total`,
  prevMonth: "Previous month",
  nextMonth: "Next month",
  dayLabel: (month: number, day: number, weekday: number) => `${WEEKDAY_CHAR[weekday]}, ${monthShort(month)} ${day}`,
  dayNoPlay: "Not played",
  dayPlayingHint: "Playtime is added after the game exits",
  monthTopTitle: "Top played",
  dayDeleted: "The instances played that day have been deleted",
  noRecords: "No play history yet",
  statsError: "Couldn't load play history",

  // ---- 游玩洞察。数据块很窄，环比一行控制在二十个字符上下，免得折行
  insightsTitle: "Playtime insights",
  insightsSubtitle: "Your last 7 days",
  week: "Last 7 days",
  hours: "hr",
  dayUnit: (n: number) => (n === 1 ? "day" : "days"),
  weekDelta: (percent: number) => `${percent >= 0 ? "+" : ""}${percent}% vs. prior week`,
  weekNoPrevious: "None in prior week",
  streakWeek: "A full week",
  streakKeep: "Keep it up",
  topLoader: "Top loader",
  topLoaderShare: (percent: number) => `${percent}% of last 30 days`,
  topLoaderUnknown: "Unknown",
  none: "None yet",
  total: "Total playtime",
  totalUnknown: "Unknown",
  instanceCount: (n: number) => (n === 1 ? "1 instance" : `${n} instances`),
  weekBloomLabel: "Daily playtime, last 7 days",
  weekBloomToday: "Today",
  // 今天也写星期的首字母：它已经用字色与字重标出来了，写 T 反而会和周二、周四混淆
  weekBloomDayShort: (weekday: number, _isToday: boolean) => WEEKDAY_CHAR[weekday].charAt(0),

  // ---- 资讯
  newsTitle: "News",
  newsSubtitle: "Game updates and official events",
  offline: "Offline",
  /** 副标题放不下时从末尾截断，离线这一段放在前面。 */
  withOffline: (subtitle: string) => `Offline · ${subtitle}`,
  newsError: "Can't load news right now",
  launcherNewsError: (reason: string) => `Can't load ${APP_NAME_EN} news right now: ${reason}`,
  newsNeedsNetwork: "Connect to the internet to load news",
  newsEmpty: "No news right now",
  newsOpen: (name: string) => `Open “${name}”`,
  newsCreate: (version: string) => `New instance with ${version}`,
  close: "Close",

  // ---- 固定的服务器
  serversTitle: "Pinned servers",
  serversSubtitle: (n: number) => `${n} ${n === 1 ? "server" : "servers"} · Players and latency`,
  serversSubtitleEmpty: "Pin your most-used servers here",
  serversOffline: (subtitle: string) => `This computer is offline · ${subtitle}`,
  pinServer: "Pin server",
  allPinned: "All servers are pinned",
  pickAll: (n: number) => `All ${n} servers…`,
  pickerTitle: "Pin server",
  pickerSubtitle: "Click a server from the game's multiplayer list to pin it to Home",
  pickerPin: (name: string) => `Pin ${name}`,
  knownLoading: "Loading the server list…",
  knownError: "Couldn't load the server list",
  knownEmpty: "No servers in the multiplayer list yet",
  enterAddress: "Enter address…",
  addressTitle: "Enter server address",
  addressNameLabel: "Name",
  addressNameHint: "If left blank, the address is shown",
  addressLabel: "Address",
  addressPlaceholder: "play.example.org:25565",
  addressRequired: "Enter a server address",
  addressDuplicate: "Another pinned server already uses this address",
  editServer: "Edit server…",
  editServerTitle: "Edit server",
  saveServer: "Save",
  moveUp: "Move up",
  moveDown: "Move down",
  pinAction: "Pin",
  cancel: "Cancel",
  serversEmptyTitle: "No pinned servers yet",
  serversEmptyBody: "Click the plus sign in the upper-right corner, then choose from the server list or enter an address.",
  pinnedError: "Couldn't load the pinned servers",
  pingError: (reason: string) => `Couldn't measure latency: ${reason}`,
  online: (online: number, max: number) => `${formatCount(online)}/${formatCount(max)} online`,
  lastOnline: (relative: string, online: number) => `${formatCount(online)}\u00a0online ${relative}`,
  latency: (ms: number) => `${ms} ms`,
  latencyLabel: (ms: number) => `Latency: ${ms} ms`,
  unreachable: "Unreachable",
  pinging: "Pinging…",
  copyAddress: "Copy address",
  copied: "Copied",
  unpin: "Unpin",
  serverMore: (name: string) => `More actions for ${name}`,
  join: "Join",
  joinRunning: (instance: string) => `“${instance}” is running`,
  joinLaunching: (instance: string) => `“${instance}” is starting`,
  joinBackingUp: (instance: string) => `Can't join while worlds in “${instance}” are being processed`,
  joinInherited: (instance: string, user: string) => `Can't join while instance “${user}” is using “${instance}”`,
  joinPickerLabel: (server: string) => `Choose an instance for joining “${server}”`,
  joinPickerTitle: "Choose an instance to join with",
  joinVersion: (mcVersion: string, loader: string | null) => (loader === null ? mcVersion : `${mcVersion} ${loader}`),
  joinVersionInline: (version: string) => `· ${version}`,
  rememberChoice: "Remember this choice",
  joinServer: "Join server",
  // 菜单项右侧还有实例名或原因，标签写长了会被截断
  switchJoinInstance: "Change instance",
  rechooseJoinInstance: "Choose instance",
  joinInstanceGone: "No longer exists",
  forgetJoinInstance: "Forget the chosen instance",
  joinEmptyTitle: "No instance can join a server yet",
  joinEmptyBody: "Create an instance with version 1.6 or later, then join.",
  saveJoinError: "Couldn't save the instance to join with",

  // ---- 共用
  worldsError: "Couldn't load the world list",
} satisfies Copy<typeof zh.HOME_COPY>;

export const NEWS_TAG_LABEL = {
  release: "Release",
  snapshot: "Snapshot",
  event: "Event",
  launcher: APP_NAME_EN,
} satisfies Copy<typeof zh.NEWS_TAG_LABEL>;
