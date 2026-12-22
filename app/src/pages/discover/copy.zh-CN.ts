// 发现页、资源详情、安装面板与整合包导入文案的简体中文源表。只放文字：字符串，或只做插值的函数。插值一律经 domain/format 格式化。

import { SLOW_LOADING_HINT } from "../../copy/common";
import { formatBytes, formatCount } from "../../domain/format";
import { PLATFORM_TIMEOUT_MS } from "../../domain/limits";
import { APP_NAME } from "../../lib/app-info";
import type { DiscoverKind } from "../../state/route";
import type { SortField } from "../../state/queries/discover";

/** 类型标：一个资源是什么。 */
export const KIND_LABEL: Readonly<Record<DiscoverKind, string>> = {
  all: "全部",
  mod: "Mod",
  modpack: "整合包",
  resourcepack: "资源包",
  shader: "光影",
  datapack: "数据包",
  world: "地图",
};

/** 类型标签条：点开看一类资源。英文在这里用复数，与类型标的单数不同。 */
export const KIND_TAB_LABEL: Readonly<Record<DiscoverKind, string>> = {
  all: "全部",
  mod: "Mod",
  modpack: "整合包",
  resourcepack: "资源包",
  shader: "光影",
  datapack: "数据包",
  world: "地图",
};

/** 搜不到时空状态的标题，按类型各写一句。 */
export const EMPTY_WITH_QUERY: Readonly<Record<DiscoverKind, (query: string) => string>> = {
  all: (query) => `未找到与「${query}」相关的资源`,
  mod: (query) => `未找到与「${query}」相关的 Mod`,
  modpack: (query) => `未找到与「${query}」相关的整合包`,
  resourcepack: (query) => `未找到与「${query}」相关的资源包`,
  shader: (query) => `未找到与「${query}」相关的光影`,
  datapack: (query) => `未找到与「${query}」相关的数据包`,
  world: (query) => `未找到与「${query}」相关的地图`,
};

/** 没有关键词、只按筛选条件也找不到时的标题。 */
export const EMPTY_NO_QUERY: Readonly<Record<DiscoverKind, string>> = {
  all: "暂无符合条件的资源",
  mod: "暂无符合条件的 Mod",
  modpack: "暂无符合条件的整合包",
  resourcepack: "暂无符合条件的资源包",
  shader: "暂无符合条件的光影",
  datapack: "暂无符合条件的数据包",
  world: "暂无符合条件的地图",
};

/**
 * 分类的中文名，热门分类与资源详情的标签行共用。键是 Modrinth /v2/tag/category 里 Mod、整合包、资源包、光影的全集
 * （数据包沿用 Mod 的分类）；服务器目录的分类不收，发现页搜不到那类工程。
 */
export const CATEGORY_NAME = {
  "8x-": "8x 及以下",
  "16x": "16x",
  "32x": "32x",
  "48x": "48x",
  "64x": "64x",
  "128x": "128x",
  "256x": "256x",
  "512x+": "512x 及以上",
  adventure: "冒险",
  atmosphere: "大气",
  audio: "音效",
  blocks: "方块",
  bloom: "泛光",
  cartoon: "卡通",
  challenging: "高难度",
  "colored-lighting": "彩色光照",
  combat: "战斗",
  "core-shaders": "核心光影",
  cursed: "猎奇",
  decoration: "装饰",
  economy: "经济",
  entities: "实体",
  environment: "环境",
  equipment: "装备",
  fantasy: "幻想",
  foliage: "植被",
  fonts: "字体",
  food: "食物",
  "game-mechanics": "游戏机制",
  gui: "界面",
  high: "高负载",
  items: "物品",
  "kitchen-sink": "大杂烩",
  library: "前置",
  lightweight: "轻量",
  locale: "语言",
  low: "低负载",
  magic: "魔法",
  management: "管理",
  medium: "中负载",
  minigame: "小游戏",
  mobs: "生物",
  modded: "适配 Mod",
  models: "模型",
  multiplayer: "多人",
  optimization: "优化",
  "path-tracing": "路径追踪",
  pbr: "PBR 材质",
  potato: "低配友好",
  quests: "任务",
  realistic: "写实",
  reflections: "反射",
  screenshot: "截图向",
  "semi-realistic": "半写实",
  shadows: "阴影",
  simplistic: "简约",
  social: "社交",
  storage: "存储",
  technology: "科技",
  themed: "主题",
  transportation: "运输",
  tweaks: "微调",
  utility: "实用",
  "vanilla-like": "原版风",
  worldgen: "世界生成",
} as const;

/** 点「更多」展开后各组分类的标题，照 Modrinth 标签表的分组；只有一组的类型写「全部分类」。 */
export const CATEGORY_GROUP_LABEL = {
  all: "全部分类",
  style: "风格",
  content: "内容",
  features: "特性",
  resolution: "分辨率",
  performance: "性能",
} as const;

/** 紧凑档收起时放几枚热门分类：最窄的窗口里连同「更多」排得进一行，枚数按各语言分类名的长短定。 */
export const COMPACT_HOT_COUNT: number = 5;

/** 常规档收起时放几枚热门分类，定法同上，按默认的 1120 宽窗口算；七枚是全部。 */
export const REGULAR_HOT_COUNT: number = 7;

/** 紧凑档的工具条要不要收紧（类型标签间距变小、筛选按钮只留图标）：只给照常排放不进一行的语言打开。 */
export const COMPACT_TOOLBAR_TIGHT: boolean = false;

export const SORT_LABEL: Readonly<Record<SortField, string>> = {
  relevance: "相关度",
  downloads: "下载量",
  follows: "关注数",
  newest: "最新发布",
  updated: "最近更新",
};

export const SEARCH_COPY = {
  eyebrow: "Modrinth · CurseForge",
  importButton: "导入整合包文件",
  placeholder: "搜索 Mod、整合包等资源…",
  label: "搜索资源",
  hotCategories: "热门分类",
  /** 热门分类那一排末尾的展开键：展开后列出这种类型的全部分类。 */
  moreCategories: "更多",
  lessCategories: "收起",
  clearCategories: "清除分类",
  kindTabs: "资源类型",
  fitLabel: "适配实例",
  fitAny: "适配：不限",
  fitOption: (name: string) => `适配：${name}`,
  filter: "筛选",
  filterWithCount: (n: number) => `筛选，${n} 个条件生效`,
  filterPanel: "筛选条件",
  sortLabel: "排序",
  platformRow: "平台",
  platformAll: "全部",
  /** 这一类资源只有一个平台有：平台那一行不能选，写明是哪个。kind 取标签条上的写法。 */
  platformOnly: (kind: string, platform: string) => `${kind}仅由 ${platform} 提供`,
  gameVersionRow: "游戏版本",
  gameVersionAny: "不限",
  showSnapshots: "显示快照",
  loaderRow: "加载器",
  loaderAny: "不限",
  reset: "重置",
  resultCount: (total: number) => `约 ${formatCount(total)} 个结果`,
  searching: "搜索中…",
  /** 说明行里接在「搜索中…」后面的慢提示：行宽按它留位，各语言按自己的长短定。 */
  searchingSlow: SLOW_LOADING_HINT,
  clearFilters: "清除筛选",
  /** 选中的分类里有 CurseForge 没有对应的：列出是哪几个，取消它们即可搜到 CurseForge 的结果。 */
  onlyModrinthUnmapped: (names: readonly string[]) => `仅 Modrinth（CurseForge 无${names.map((name) => `「${name}」`).join("")}分类）`,
  onlyModrinthKeyMissing: "仅 Modrinth（未配置 CurseForge 密钥）",
  /** 平台只选了 CurseForge、它又没有参与：结果是空的，只写原因。 */
  curseForgeUnmapped: (names: readonly string[]) => `CurseForge 无${names.map((name) => `「${name}」`).join("")}分类`,
  curseForgeKeyMissing: "未配置 CurseForge 密钥",
  end: "已显示全部结果",
  tooMany: "结果过多，请使用更具体的关键词",
  nextFailed: (reason: string) => `无法加载下一页：${reason}`,
  retry: "重试",
  emptyBody: "请更换关键词或清除筛选。",
  /** 一个平台的失败与原因，两个平台都失败时各写一行。 */
  platformFailed: (platform: string, reason: string) => `${platform}：${reason}`,
  partialFailed: (failed: string, other: string) => `${failed} 暂无响应，下方只显示 ${other} 的结果。`,
  allFailed: "暂时无法连接资源平台",
  timeout: "请求超时",
  timeoutBody: `资源平台 ${PLATFORM_TIMEOUT_MS / 1000} 秒内未响应。`,
  offlineBanner: "无网络连接",
  offlineBannerBody: "搜索与安装需要联网。网络恢复后将自动刷新。",
  offlineEmpty: "无法连接网络",
  offlineEmptyBody: "联网后才能搜索资源。",
  offlineInstall: "无网络连接",
  offlineInstallBody: "请在网络恢复后安装",
} as const;

export const CARD_COPY = {
  open: (title: string) => `${title}，查看详情`,
  authorUnknown: "作者未知",
  byline: (author: string, relative: string | null) => (relative === null ? author : `${author} · ${relative}更新`),
  installed: (n: number) => `已安装到 ${n} 个实例`,
  fromPack: (n: number) => `已有 ${n} 个实例来自此整合包`,
  /** 底栏加载器的读屏名与悬停提示。 */
  loaders: (names: readonly string[]) => `支持 ${names.join("、")}`,
  /** 底栏排不下全部加载器名称时的写法，first 是第一个的名称。 */
  loadersMore: (first: string, total: number) => `${first} 等 ${total} 种`,
  downloads: (n: number) => `下载 ${formatCount(n)}`,
  follows: (n: number) => `关注 ${formatCount(n)}`,
} as const;

/** 中文名：结果上方的中文查询说明，结果卡与详情页上中文名的出处。 */
export const ZH_COPY = {
  /** 中文名带英文名：「机械动力（Create）」；没有英文名时只写中文名。 */
  nameWithEn: (zh: string, en: string | null) => (en === null ? zh : `${zh}（${en}）`),
  searchedAs: (name: string) => `已按「${name}」搜索`,
  searchedRaw: "已按原文搜索",
  others: "其他候选",
  pick: (name: string) => `按「${name}」搜索`,
  searchRaw: "按原文搜索",
  noMatch: "内置对照表中未找到此中文名，已按原文搜索。请尝试使用英文名。",
  source: "中文名来自 MC 百科",
} as const;

export const DETAIL_COPY = {
  close: "关闭",
  back: (name: string) => `返回 ${name}`,
  loadFailed: "无法加载资源详情",
  by: (author: string | null, summary: string) => `by ${author === null ? CARD_COPY.authorUnknown : author} · ${summary}`,
  /** 详情里是当前来源一个平台的数，搜索结果的合并卡是两个平台之和：写明平台，免得看成同一个数前后不一。 */
  statDownloads: (platform: string) => `${platform} 下载量`,
  statFollows: (platform: string) => `${platform} 关注数`,
  statLatest: "最新版本",
  statUpdated: "更新于",
  statFileSize: "文件大小",
  statPackSize: "整合包大小",
  notProvided: "平台未提供",
  noVersion: "暂无可用版本",
  tabsLabel: "资源详情",
  tabIntro: "介绍",
  tabVersions: "版本",
  source: "来源",
  noBody: "作者未提供介绍。",
  loadersTitle: "支持的加载器",
  gameVersionsTitle: "支持的游戏版本 · 绿色为已有实例的版本",
  moreVersions: (n: number) => `等 ${n} 个版本`,
  depsTitle: "必需前置 · 安装时自动包含，已安装的将跳过",
  depMeta: (author: string | null, latest: string | null) =>
    [author === null ? CARD_COPY.authorUnknown : author, latest === null ? DETAIL_COPY.noVersion : latest].join(" · "),
  depOpen: (title: string) => `查看前置 ${title}`,
  onlyFits: "仅显示可安装到已有实例的版本",
  loadMore: "加载更多",
  versionsEmptyFit: "暂无可安装到已有实例的版本",
  versionsEmpty: "此资源尚未发布版本",
  versionsFailed: "无法加载版本列表",
  versionsLabel: "全部版本",
  // 只有 CurseForge 会截断；平台没写明文件列表的排序，不能说成「最近的」
  versionsTruncated: "CurseForge 上的文件过多，此处只列出其中一部分。未找到的版本请到 CurseForge 网页查看",
  /** 列得下的几个游戏版本。 */
  gameVersionList: (versions: readonly string[]) => versions.join("、"),
  /** 列不下时：前几个加上总数。 */
  manyGameVersions: (head: readonly string[], total: number) => `${head.join("、")} 等 ${total} 个`,
  /** 版本行的加载器标签的读屏名。 */
  loaderList: (names: readonly string[]) => names.join("、"),
  externalPage: "在网页上打开",
} as const;

export const INSTALL_COPY = {
  panelLabel: "安装目标",
  title: "安装到",
  installable: (n: number) => `${n} 个实例可安装 · 可多选`,
  noneInstallable: "暂无可安装的实例",
  noInstances: "暂无实例。请先新建实例再安装。",
  createInstance: "新建实例",
  /** 有实例、但没有一个装得了这个 Mod。按钮打开新建流程，游戏版本与加载器已按这个 Mod 选好。 */
  noneSuits: "现有实例均不支持此 Mod。",
  /** 同上，但选定了具体版本：别的版本可能装得进现有实例，只说这一个版本。 */
  noneSuitsVersion: "现有实例均不支持此版本。",
  /** 同上两句，但有实例能经 Sinytra Connector 安装、复选框尚未勾上：只说不原生支持，免得与复选框说法矛盾。 */
  noneSuitsBridgeable: "现有实例均不原生支持此 Mod，也可经 Connector 安装。",
  noneSuitsVersionBridgeable: "现有实例均不原生支持此版本，也可经 Connector 安装。",
  createForMod: "新建可安装此 Mod 的实例",
  versionLabel: "版本",
  versionAuto: "自动",
  /** 展开后「自动」一项的第二行；收起时只写「自动」，触发器旁边还有「另存为…」，放不下解释。 */
  versionAutoHint: "每个实例取最合适的版本",
  /** 版本选择旁的按钮：把选定版本的文件存到玩家选的文件夹，不装进实例。 */
  saveAs: "另存为…",
  /** 「另存为…」在「自动」时不可用的原因：自动是每个实例各取一个版本，没有单独的一个文件。 */
  saveAsNeedsVersion: "请先选择版本",
  /** 系统选择文件夹对话框的标题。 */
  saveAsTitle: "选择保存位置",
  saveAsOffline: "请在网络恢复后下载",
  filterInstances: "筛选实例",
  targetsLabel: "选择目标实例",
  noMatchedTargets: "未找到名称匹配的实例",
  verdict: {
    compatible: "兼容",
    updatable: "可更新",
    maybe: "可能可行",
    installed: "已安装",
    unavailable: "不可用",
    incompatible: "不兼容",
  },
  /** 目标行复选框的无障碍名：实例名、判定与原因。 */
  targetLabel: (instance: string, verdict: string, reason: string | null) => (reason === null ? `${instance}，${verdict}` : `${instance}，${verdict}，${reason}`),
  /** 行尾的标签或存档的勾选框已说明是更新，只写版本的变化，窄栏里两个版本号都看得到。 */
  updateReason: (from: string, to: string) => `${from} → ${to}`,
  installedInWorld: (world: string) => `已安装到存档「${world}」`,
  installedInWorlds: (count: number) => `已安装到 ${count} 个存档`,
  instanceInstalling: "实例正在安装",
  instanceBroken: "实例已损坏，请先修复",
  /** 补全修不好的损坏实例：叫人先修复是让人去做做不成的事，改为写出后端给的原因（原文照登，过长时悬停看全文）。 */
  instanceUnrepairable: (reason: string) => `实例已损坏：${reason}`,
  /** 整合包没导入完：补全补不回整合包里的 Mod 与配置，只能删掉重新导入。 */
  instanceNeedsReimport: "整合包导入未完成，请删除后重新导入",
  /** 目标行里放得下，不截断；说的是哪个实例，行上已经写着。 */
  instanceMoving: "正在移动到其他游戏目录",
  instanceCloning: "正在复制",
  updateRunning: "游戏正在运行，退出后才能更新",
  judging: "正在判断能否安装…",
  readingWorlds: "正在读取存档…",
  worldsFailed: (message: string) => `无法读取存档：${message}`,
  noWorlds: "暂无存档，请先在游戏中创建世界",
  shaderNeedsLoader: "需要先安装 Iris、Oculus 或 OptiFine 才能加载光影",
  /** 一个实例下的存档勾选组的读屏名。 */
  worldSelect: (instance: string) => `${instance}：安装到存档`,
  matchesFailed: "无法判断可安装到哪些实例",
  irisFailed: "无法查询 Iris 可安装到哪些实例",
  previewTitle: "将一并安装",
  previewGroup: (name: string) => `「${name}」`,
  /** 前置行的标签不带声明方：声明方的名字长短不定，写进标签会把这一行的名称挤没。是谁的前置、谁的可选前置放在标签的提示里。 */
  requiredTag: "前置",
  requiredBy: (name: string) => `${name} 的前置`,
  optionalTag: "可选前置",
  optionalOf: (name: string) => `${name} 的可选前置`,
  /** 可选前置复选框的无障碍名。 */
  optionalPick: (instance: string, name: string) => `${instance}：一并安装 ${name}`,
  satisfied: "已满足，跳过",
  satisfiedDelisted: "已安装，平台上未找到此版本",
  planLoading: "正在计算需要一并安装的文件…",
  planFailed: "无法计算需要一并安装的文件",
  skipped: "前置说明：",
  maybeWarn: (name: string, reason: string) => `「${name}」只是可能可行：${reason}`,
  withIris: "一并安装 Iris Shaders",
  irisName: "Iris Shaders",
  withConnector: "经 Sinytra Connector 安装到 Forge、NeoForge 实例",
  withConnectorHint: "Sinytra Connector 让 Forge、NeoForge 加载 Fabric Mod，目前仍是测试版，部分 Mod 无法运行。",
  viaConnector: "经 Sinytra Connector 运行，可能无法正常工作",
  connectorNote: "将同时安装 Sinytra Connector 与 Forgified Fabric API。出现问题时，请先移除这个 Mod；Connector 环境下的问题请勿报告给 Mod 作者。",
  connectorEol: "Connector 的 1.20.1 版本已停止维护。",
  footNone: "请勾选实例后安装",
  /** 从面板新建的实例还在安装。 */
  footAwaiting: (instance: string) => `「${instance}」安装完成后将自动勾选`,
  footSelected: (instances: number, files: number, bytes: number | null) =>
    bytes === null ? `已选 ${instances} 个实例 · 共 ${files} 个文件待下载` : `已选 ${instances} 个实例 · 共 ${files} 个文件待下载 · 约 ${formatBytes(bytes)}`,
  footCounting: (instances: number) => `已选 ${instances} 个实例 · 正在计算需要下载的文件…`,
  cancel: "取消",
  update: "更新",
  install: "安装",
  installMany: (n: number) => `安装到 ${n} 个实例`,
  installManyWorlds: (n: number) => `安装到 ${n} 个存档`,
  blocked: "作者不允许在启动器中下载此资源，只能从 CurseForge 网页下载。",
  /** 打开了「自动下载受限的 CurseForge 文件」时的同一处：只说明，不拦安装。下不到的以失败的任务给出清单。 */
  blockedAutoTry: (setting: string) => `作者不允许启动器直接下载此资源。已开启「${setting}」。安装时将先尝试直接下载，无法下载时再列出需要手动下载的文件。`,
  openWeb: "打开网页",
} as const;

export const MODPACK_COPY = {
  panelLabel: "安装为新实例",
  title: "安装为新实例",
  createdTitle: "新实例",
  hint: "整合包始终单独创建一个实例",
  name: "名称",
  version: "版本",
  versionHint: (mcVersion: string | null) => (mcVersion === null ? "未标注游戏版本" : `游戏版本 ${mcVersion}`),
  changeCover: "更换封面",
  coverPanel: "更换封面",
  coverOption: (name: string) => `封面：${name}`,
  modCount: (n: number) => `${n} 个 Mod`,
  download: (bytes: number) => `下载约 ${formatBytes(bytes)}`,
  remoteFiles: (n: number) => `${n} 个文件需要下载`,
  summaryLoading: "正在读取整合包清单…",
  summaryFailed: "无法预先读取整合包清单。Mod 数与下载大小在导入时才能得知",
  packBlocked: "作者不允许启动器直接下载此整合包。开始安装后将列出需要从 CurseForge 网页手动下载的文件。",
  packBlockedListed: "作者不允许启动器直接下载此整合包。请从 CurseForge 网页手动下载。",
  duplicate: (n: number, first: string) => `已有 ${n} 个来自此整合包的实例（「${first}」）。再次安装将创建一个独立的新实例。`,
  overrides: (n: number, bytes: number) => `包内自带 ${n} 个文件 · ${formatBytes(bytes)}`,
  memory: "内存跟随全局设置",
  memoryAuto: "内存跟随全局设置，将按大型整合包档位分配",
  pin: (next: number, limit: number) => `将自动固定到侧栏（${next}/${limit}）`,
  pinFull: (limit: number) => `侧栏固定位已满（${limit}/${limit}），此实例不会自动固定`,
  noGameVersion: "此版本未标注游戏版本，无法创建实例",
  versionsFailed: "无法加载整合包的版本列表，只能安装最新版本",
  queued: "排队中，前面的任务完成后开始",
  downloading: (pct: string) => `正在下载 · ${pct}`,
  /** 在下载任务页或下载快览里暂停了这个安装。 */
  paused: (pct: string) => `已暂停 · ${pct}`,
  background: "已显示在侧栏与实例库中。关闭此窗口不影响下载。",
  /** 入队时侧栏固定位已满，新实例没有排进侧栏。 */
  backgroundUnpinned: "已显示在实例库中。关闭此窗口不影响下载。",
  ready: (name: string) => `「${name}」已就绪。`,
  cancelled: "安装已取消，已移除未完成的实例。已下载的文件将保留 7 天，期间再次安装时无需重新下载。",
  /** 排队时就取消了：还没下载任何文件。 */
  cancelledQueued: "安装已取消，已移除未完成的实例。",
  failed: (reason: string) => `安装失败：${reason}`,
  footNote: (mcVersion: string | null, loader: string, modCount: number | null) =>
    [mcVersion, loader, modCount === null ? null : `${modCount} 个 Mod`].filter((part): part is string => part !== null).join(" · "),
  cancel: "取消",
  close: "关闭",
  viewInstance: "查看实例",
  reinstall: "重新安装",
  retry: "重试",
  install: "安装为新实例",
  viewBlocked: "查看这些文件",
  bundledJars: (n: number) => `包内自带 ${n} 个 jar，未经平台验证`,
  viewBundledJars: "查看",
  autoUpdate: "启动前自动更新",
  autoUpdateHint: "安装完成后将引导确认开启。",
} as const;

export const IMPORT_COPY = {
  title: "导入整合包文件",
  dropTitle: "将整合包文件拖放到此处",
  dropHint: "支持 Modrinth、CurseForge、MCBBS、HMCL 与 MultiMC 格式的 .mrpack 与 .zip",
  pick: "选择文件",
  /** 打开系统选择文件对话框失败时的通知标题。 */
  pickFailed: "无法打开文件选择",
  /** 路径输入框上方的说明：拖放与对话框之外，也可以直接粘贴完整路径。 */
  pathCaption: "或输入文件的完整路径",
  pathLabel: "整合包文件的完整路径",
  pathPlaceholder: "例如 D:\\Downloads\\pack.mrpack",
  read: "读取",
  reading: (file: string) => `正在读取 ${file}…`,
  versionReadonly: (version: string | null) => (version === null ? "整合包未标注版本号" : `版本 ${version}`),
  /** 任务详情里的版本位：清单没写版本号时。 */
  unversioned: "未标注版本号",
  changeFile: "更换文件",
  submit: "导入为新实例",
  started: (name: string) => `已开始导入「${name}」`,
  startedBody: "进度见下载任务",
  errorExtension: "只支持 .mrpack 与 .zip 文件",
  errorManifestMissing: "此压缩包中未找到可识别的整合包清单，可能不是整合包",
  errorManifestInvalid: (message: string) => `无法读取整合包清单：${message}`,
  errorCorrupt: "文件不完整或已损坏，请重新下载后重试",
  errorNetwork: "CurseForge 整合包需要联网向平台查询文件信息。请连接网络后重新读取",
  errorCompression: (entry: string) => `此整合包使用了不支持的压缩方式（${entry}）。请使用整合包作者发布的原始文件重试`,
  modsTitle: (n: number) => `包内 Mod · ${n}`,
  modsLabel: "包内 Mod",
  extrasTitle: "其他可选文件",
  tagBundled: "包内自带",
  tagBlocked: "需手动下载",
  tagFound: "已找到",
  tagOptional: "可选",
  optionalLabel: (file: string) => `安装 ${file}`,
  bundledJarsTitle: (n: number) => `包内自带的 jar · ${n}`,
  bundledJarsLabel: "包内自带的 jar",
  bundledJarsNote: "这些文件随整合包提供，未经 Modrinth 或 CurseForge 验证。",
  bundledJarSize: (bytes: number) => formatBytes(bytes),
  /** 覆盖层 jar 的落点不直接在 mods/ 下，加载器不加载它。 */
  tagNotLoaded: "不在 mods 目录",
  blockedNotice: (n: number) => `${n} 个文件需要从 CurseForge 网页手动下载。下载完成前无法导入。`,
  viewBlocked: "查看这些文件",
  submitBlocked: (n: number) => `仍有 ${n} 个文件需要手动下载`,
  rereading: (file: string) => `正在重新读取 ${file}…`,
  /** 包里写着、导入时不采用的内容；组件的写法与从其他启动器导入相同。 */
  leftOutTitle: "以下内容不会导入",
  leftOut: {
    jvm_args: "JVM 参数",
    game_args: "游戏参数",
    commands: "启动前后执行的命令",
    update_server: "服务器自动更新地址",
  },
  leftOutList: (items: readonly string[]) => items.join("、"),
} as const;

export const BLOCKED_COPY = {
  enableRetry: "开启自动下载并重试",
  autoEnabled: "已开启自动下载",
  retryHint: "再次点击安装或导入时，将自动尝试直接下载。",
  enableWatch: "开启下载文件夹自动识别",
  openDownloads: "打开系统下载文件夹",
  title: "需要手动下载的文件",
  intro: (n: number) => `这 ${n} 个文件的作者不允许启动器直接下载。请从 CurseForge 网页下载后，返回此处重新检查。`,
  /** 自动识别开着时替换 intro。 */
  introWatching: (n: number) => `这 ${n} 个文件的作者不允许启动器直接下载。请从 CurseForge 网页下载。文件保存到系统的下载文件夹后将自动识别。`,
  /**
   * 按「自动下载受限的 CurseForge 文件」的当前取值给的一句提示：开关默认关着，碰到这类文件时在这里让人知道有它。
   * 关着时可以在清单里直接打开，避免跳去设置丢掉正在进行的导入。
   * 开着时按入口说：失败任务的清单可能是打开这一项之前留下的，底栏另给「重新安装」再试；导入时的清单来自刚读的预览，已经试过直接下载。
   */
  restrictedSetting: {
    off: (section: string, setting: string) => `在「设置 · ${section}」中开启「${setting}」后，重新安装或重新导入时${APP_NAME}将先尝试直接下载。`,
    /** 另存任务失败后的清单：文件不装进实例，说「重新下载」。 */
    offSave: (section: string, setting: string) => `在「设置 · ${section}」中开启「${setting}」后，重新下载时${APP_NAME}将先尝试直接下载。`,
    on: {
      failed: (setting: string) => `已开启「${setting}」。清单中只保留${APP_NAME}无法直接下载的文件。如清单在开启此项前生成，点击「重新安装」将再次尝试。`,
      save_failed: (setting: string) => `已开启「${setting}」。清单中只保留${APP_NAME}无法直接下载的文件。如清单在开启此项前生成，点击「重新下载」将再次尝试。`,
      import: (setting: string) => `已开启「${setting}」。清单中的文件${APP_NAME}也无法直接下载，仍需手动下载。`,
    },
  },
  destination: (dir: string) => `安装到 ${dir}/`,
  found: "已找到",
  missing: "尚未找到",
  openWeb: "打开网页",
  openWebLabel: (file: string) => `打开网页：${file}`,
  footNote: "下载完成后请选择文件所在的文件夹",
  /** 自动识别开着时替换 footNote：手动检查只用于其他位置。 */
  footNoteWatching: "文件保存在其他位置时，请选择文件所在的文件夹",
  close: "关闭",
  check: "已下载，重新检查",
  checking: "正在检查…",
  partial: (found: number, missing: number) => `已找到 ${found} 个，仍缺 ${missing} 个。文件需与网页上的完全一致，重命名后也可识别。`,
  allFound: (n: number) => `${n} 个文件都已找到。`,
  continueImport: "继续导入",
  reinstall: "重新安装",
  redownload: "重新下载",
  pickTitle: "选择已下载文件所在的文件夹",
  /** 打开网页、取下载文件夹、选文件夹失败时的通知标题。 */
  openFailed: "无法打开网页",
  checkFailed: "无法检查已下载的文件",
  /** 自动识别出错时的通知标题；本次打开期间不再自动识别。 */
  watchFailed: "无法自动识别下载文件夹中的文件",
} as const;
