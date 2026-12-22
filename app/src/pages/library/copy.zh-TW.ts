// 实例库页面文案的繁体中文译表。

import { joinMixed, LOADER_NAME } from "../../copy/common";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { sentence } from "../../copy/session";
import { formatCount, formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const LIBRARY_COPY = {
  subtitle: (count: number, pinned: number | null, minutes: number | null) =>
    [`共 ${count} 個實例`, ...(pinned === null ? [] : [`${pinned} 個已釘選`]), minutes === null ? "無法讀取累計時間" : `累計 ${formatPlaytime(minutes)}`].join(" · "),
  subtitleEmpty: "尚無實例",
  importModpack: "匯入整合包",
  settingsAvailable: (count: number) => `目前目錄中有 ${formatCount(count)} 個實例可匯入 PCL 或 HMCL 的版本設定（記憶體、Java 等）。`,
  reviewSettings: "檢視並匯入",
  dismissSettings: "略過",
  importLauncher: "從其他啟動器匯入",
  create: "建立實例",

  filterLabel: "依載入器篩選",
  filterAll: "全部",
  searchPlaceholder: "搜尋名稱或版本",
  sortLabel: "排序方式",
  sort: { recent: "最近遊玩", name: "名稱", playtime: "遊玩時間" },
  directoryLabel: "遊戲目錄",
  dirVersions: (count: number) => `${count} 個版本`,
  dirVersionsUnknown: "無法讀取版本數",

  repairTitle: (count: number) => `${count} 個實例需要修復`,
  partlyRepairableTitle: (count: number, repairable: number) => `${count} 個實例無法啟動，其中 ${repairable} 個可修復`,
  unrepairableTitle: (count: number) => `${count} 個實例無法透過補齊檔案修復`,
  unreadableTitle: (count: number) => `${count} 個實例暫時無法啟動`,
  mixedTitle: (count: number) => `${count} 個實例無法啟動`,
  repairOne: "立即修復",
  repairAll: "全部修復",
  showRepairDetails: "檢視明細",
  hideRepairDetails: "收合明細",

  current: "目前",
  signedPackTag: "自行託管",
  openCard: (name: string) => `開啟「${name}」`,
  packHint: (hint: string) => `${PACK_CHECK_COPY.hintLabel}：${hint}`,
  moreLabel: (name: string) => `「${name}」的更多動作`,
  noDescription: "自建實例，尚無簡介",
  signedNoDescription: "伺服器整合包，尚無簡介",
  statsLabel: "遊玩概況",
  lastPlayed: "上次遊玩",
  playtime: "累計遊玩時間",
  playUnknown: "無法讀取",
  modCount: "模組數",
  worldCount: "存檔數",

  pin: (name: string) => `將「${name}」釘選到側邊欄`,
  unpin: (name: string) => `從側邊欄取消釘選「${name}」`,
  pinned: (name: string) => `已將「${name}」釘選到側邊欄`,
  unpinned: (name: string) => `已從側邊欄取消釘選「${name}」`,

  menu: {
    exportModpack: "匯出整合包…",
    open: "開啟詳細資訊",
    select: "設為目前實例",
    selected: "已是目前實例",
    pin: "釘選到側邊欄",
    unpin: "從側邊欄取消釘選",
    pinFull: "側邊欄最多釘選 5 個實例",
    openFolder: "開啟實例資料夾",
    move: "移動到其他遊戲目錄…",
    mods: "模組管理",
    settings: "實例設定",
    logs: "記錄檔與歷史",
    crash: "崩潰診斷",
    crashActive: "上次崩潰",
    remove: "刪除實例",
  },

  card: {
    checking: "檢查中",
    skipCheck: "略過",
    stop: "結束",
    crashed: "遊戲已崩潰",
    failed: "啟動失敗",
    defaultJava: "改回自動",
    playOffline: "離線進單人",
    openDirectory: "開啟遊戲目錄",
    reimport: "重新匯入",
  },

  createTileTitle: "建立實例",
  createTileBody: "選擇版本、載入器與封面，新實例將自動釘選到側邊欄",

  emptyTitle: "實例庫是空的",
  emptyBody: "請建立實例並選擇版本、載入器與封面，或在探索頁將整合包匯入為實例。",
  emptyAction: "前往探索頁尋找整合包",

  noMatchTitle: "沒有符合條件的實例",
  noMatchQuery: (query: string, loader: LoaderKind | null) =>
    loader === null ? `找不到與「${query}」相關的實例。` : `找不到與「${query}」相關${joinMixed("的", LOADER_NAME[loader], "實例。")}`,
  noMatchLoader: (loader: LoaderKind) => joinMixed("尚無", LOADER_NAME[loader], "實例。"),
  clearFilter: "清除篩選",

  loadErrorTitle: "無法讀取實例清單",
  retry: "重試",
  openGameDir: "開啟遊戲目錄",
  blockedTitle: "無法開啟此遊戲目錄",
  changeGameDir: "更換遊戲目錄",

  gridLabel: "實例",
  loadingLabel: "正在讀取實例清單",
} satisfies Copy<typeof zh.LIBRARY_COPY>;

export const REPAIR_BODY_COPY = {
  kind: {
    repairable: "缺少遊戲檔案",
    lost: "版本 JSON 遺失或損毀",
    unreadable: "版本 JSON 無法讀取",
  },
  summary: (parts: readonly { count: number; kind: string }[]) => parts.map(({ count, kind }) => `${count} 個${kind}`).join("，"),
  summaryOne: (name: string, kind: string) => `「${name}」${kind}`,

  repairable: "缺少遊戲檔案，補齊後即可啟動。",
  unrepairable: (reason: string) => sentence(`無法透過補齊檔案修復：${reason}`),
  unreadable: (reason: string, hint: string) => `暫時無法啟動：${sentence(reason)}${hint}`,
} satisfies Copy<typeof zh.REPAIR_BODY_COPY>;
