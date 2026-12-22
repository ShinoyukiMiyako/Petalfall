// 实例库页面文案的简体中文源表，跨页面共用的从 copy/ 引用。

import { joinMixed, LOADER_NAME } from "../../copy/common";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { sentence } from "../../copy/session";
import { formatCount, formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { SortKey } from "./model";

export const LIBRARY_COPY = {
  /** pinned 为 null 时不写固定数：窄窗口里副标题只剩一行的宽度，固定了哪些侧栏上看得到。 */
  subtitle: (count: number, pinned: number | null, minutes: number | null) =>
    [`共 ${count} 个实例`, ...(pinned === null ? [] : [`${pinned} 个固定在侧栏`]), minutes === null ? "无法读取累计时长" : `累计 ${formatPlaytime(minutes)}`].join(" · "),
  subtitleEmpty: "暂无实例",
  importModpack: "导入整合包",
  settingsAvailable: (count: number) => `当前目录有 ${formatCount(count)} 个实例可导入 PCL 或 HMCL 的版本设置（内存、Java 等）。`,
  reviewSettings: "查看并导入",
  dismissSettings: "忽略",
  importLauncher: "从其他启动器导入",
  create: "新建实例",

  filterLabel: "按加载器筛选",
  filterAll: "全部",
  searchPlaceholder: "搜索名称或版本",
  sortLabel: "排序方式",
  sort: { recent: "最近游玩", name: "名称", playtime: "游玩时长" } satisfies Readonly<Record<SortKey, string>>,
  directoryLabel: "游戏目录",
  dirVersions: (count: number) => `${count} 个版本`,
  dirVersionsUnknown: "无法读取版本数",

  /** 横幅列出的实例全都修得好时的标题；此刻被锁着、修复按钮这一轮跳过的也算在内。 */
  repairTitle: (count: number) => `${count} 个实例需要修复`,
  /** 修得好的与修不好的同列时的标题：count 数横幅列出的全部，repairable 是其中修得好的，修复按钮只管它们。 */
  partlyRepairableTitle: (count: number, repairable: number) => `${count} 个实例无法启动，其中 ${repairable} 个可修复`,
  /** 横幅列出的实例一个都修不好时的标题：补全一律被拒，不说需要修复。 */
  unrepairableTitle: (count: number) => `${count} 个实例无法通过补全修复`,
  /** 一个都修不好、而且全是版本 JSON 读不出来的：文件可能完好，放开占用或修好权限就恢复，不说修不好。 */
  unreadableTitle: (count: number) => `${count} 个实例暂时无法启动`,
  /**
   * 一个都修不好、读不出来的掺着只能删除或改名的：说补全修不好冤枉了前者，说暂时无法启动又给后者许了能恢复，
   * 标题只说眼下都起不来，各自怎么回事交给正文。
   */
  mixedTitle: (count: number) => `${count} 个实例无法启动`,
  repairOne: "立即修复",
  repairAll: "全部修复",
  showRepairDetails: "查看明细",
  hideRepairDetails: "收起明细",

  current: "当前",
  /** 自托管签名清单订阅的实例的来源标签。 */
  signedPackTag: "自托管",
  openCard: (name: string) => `打开「${name}」`,
  /** 底栏「启动」旁那行整合包提示的读屏名。 */
  packHint: (hint: string) => `${PACK_CHECK_COPY.hintLabel}：${hint}`,
  moreLabel: (name: string) => `「${name}」的更多操作`,
  noDescription: "自建实例，暂无介绍",
  /** 签名档不写平台整合包记录，没有整合包名可显示；它也不是自建的。 */
  signedNoDescription: "服务器整合包，暂无介绍",
  statsLabel: "游玩概况",
  lastPlayed: "上次游玩",
  playtime: "累计时长",
  playUnknown: "无法读取",
  modCount: "Mod 数",
  worldCount: "存档数",

  pin: (name: string) => `将「${name}」固定到侧栏`,
  unpin: (name: string) => `从侧栏取消固定「${name}」`,
  pinned: (name: string) => `已将「${name}」固定到侧栏`,
  unpinned: (name: string) => `已从侧栏取消固定「${name}」`,

  menu: {
    exportModpack: "导出整合包…",
    open: "打开详情",
    select: "设为当前实例",
    selected: "已是当前实例",
    pin: "固定到侧栏",
    unpin: "从侧栏取消固定",
    pinFull: "侧栏最多固定 5 个实例",
    openFolder: "打开实例文件夹",
    move: "移动到其他游戏目录…",
    mods: "Mod 管理",
    settings: "实例设置",
    logs: "日志与历史",
    crash: "崩溃诊断",
    crashActive: "上次崩溃",
    remove: "删除实例",
  },

  // 卡片底栏最窄约 173 px，还要放得下按钮：状态与按钮都用短写法，全称留给读屏名与悬停提示
  card: {
    checking: "检查中",
    skipCheck: "跳过",
    stop: "结束",
    crashed: "游戏已崩溃",
    failed: "启动失败",
    defaultJava: "改回自动",
    playOffline: "离线进单人",
    openDirectory: "打开游戏目录",
    reimport: "重新导入",
  },

  createTileTitle: "新建实例",
  createTileBody: "选择版本、加载器与封面，新实例将自动固定到侧栏",

  emptyTitle: "实例库为空",
  emptyBody: "请新建实例并选择版本、加载器与封面，或在发现页将整合包导入为实例。",
  emptyAction: "去发现页查找整合包",

  noMatchTitle: "暂无符合条件的实例",
  noMatchQuery: (query: string, loader: LoaderKind | null) =>
    loader === null ? `未找到与「${query}」相关的实例。` : `未找到与「${query}」相关${joinMixed("的", LOADER_NAME[loader], "实例。")}`,
  noMatchLoader: (loader: LoaderKind) => joinMixed("暂无", LOADER_NAME[loader], "实例。"),
  clearFilter: "清除筛选",

  loadErrorTitle: "无法读取实例列表",
  retry: "重试",
  openGameDir: "打开游戏目录",
  /** 游戏目录被更新的版本用过、或记数据格式的文件读不懂时的标题：正文说清原因，出路是换一个目录。 */
  blockedTitle: "无法打开此游戏目录",
  changeGameDir: "更换游戏目录",

  gridLabel: "实例",
  loadingLabel: "正在读取实例列表",
} as const;

/** 修复横幅正文：一行摘要只说有哪几类、各几个；明细里每个实例一行，名称另写在前面。实例归哪一类见 model.ts 的 repairSummary。 */
export const REPAIR_BODY_COPY = {
  /** 摘要里的几类，接在个数或实例名后面。 */
  kind: {
    repairable: "缺少游戏文件",
    lost: "版本 JSON 缺失或损坏",
    unreadable: "版本 JSON 无法读取",
  },
  summary: (parts: readonly { count: number; kind: string }[]) => parts.map(({ count, kind }) => `${count} 个${kind}`).join("，"),
  /** 只列着一个实例时点名，旁边的按钮只管它。 */
  summaryOne: (name: string, kind: string) => `「${name}」${kind}`,

  repairable: "缺少游戏文件，补全后即可启动。",
  unrepairable: (reason: string) => sentence(`无法通过补全修复：${reason}`),
  /** 版本 JSON 读不出来的：文件可能完好，说暂时无法启动，不说补全修不好；hint 是怎么恢复。 */
  unreadable: (reason: string, hint: string) => `暂时无法启动：${sentence(reason)}${hint}`,
} as const;
