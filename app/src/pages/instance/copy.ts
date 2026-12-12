// 实例详情页的文案表。五个标签页、头图与管理操作共用这一份，页面里不写散落的字符串。
// 跨页面共用的文案（启动、崩溃类别、确认框、通知）取自 copy/，这里只放本页私有的部分。
// 插值一律经 domain/format 格式化；产品名取自 app-info。

import { joinMixed, LOADER_NAME, RELEASE_CHANNEL_LABEL, SETTINGS_SECTION_LABEL } from "../../copy/common";
import { cluePointer, CRASH_SOURCE_LABEL } from "../../copy/crash";
import { LAUNCH_COPY } from "../../copy/session";
import { formatBytes, formatElapsed, formatMemory, formatPlaytime, formatRelative } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import { APP_NAME } from "../../lib/app-info";
import type { BisectTrialKind, BisectVerdict } from "../../state/crash-bisect";
import { GPU_COPY } from "../settings/copy";

export const PAGE_COPY = {
  tabsLabel: "实例详情",
  liveBadge: "实时",
  updatesBadge: (n: number) => `${n} 更新`,
} as const;

// ---------------------------------------------------------------- 头图

export const HERO_COPY = {
  eyebrowVanilla: "原版实例",
  eyebrowModded: "自建 Mod 实例",
  eyebrowModpack: (source: string) => `整合包 · ${source}`,
  modpackLocal: "本地文件",
  played: (minutes: number) => `已游玩 ${formatPlaytime(minutes)}`,
  playedUnknown: "无法读取游玩时长",
  rename: "重命名",
  renameInput: "实例名称",
  saveName: "保存名称",
  cancelRename: "取消重命名",
  renamed: (name: string) => `已重命名为「${name}」`,
  versionUnknown: "版本未知",
  broken: "文件不完整",
  /** 补全修不好是因为版本 JSON 读不出来（被占用、没有权限）：文件可能完好，标签不说文件不完整。 */
  brokenUnreadable: "无法读取版本 JSON",
  installing: (pct: string) => `安装中 ${pct}`,
  /** 整合包的就地更新与回滚借安装中的占用，标签按任务换说法。 */
  updating: (pct: string) => `更新中 ${pct}`,
  rollingBack: (pct: string) => `回滚中 ${pct}`,
  installingQueued: "等待安装",
  /** 后端报告实例在备份、恢复或导出存档（游戏退出后的自动备份也算）。 */
  backingUp: "正在备份存档…",
  /** 实例正在移到别的游戏目录，排着的移动任务也算。 */
  moving: "正在移动到其他游戏目录…",
  /** 实例正在被复制，排着的复制任务也算。 */
  cloning: "正在复制…",
  /** 升级游戏版本进行中，安装标签换成这一句。 */
  upgrading: (pct: string) => `升级中 ${pct}`,
  lastCrash: "上次崩溃",
  pin: "固定到侧栏",
  unpin: "从侧栏取消固定",
  openFolder: "打开实例文件夹",
  exportModpack: "导出整合包",
  moveInstance: "移动到其他游戏目录…",
  cloneInstance: "复制实例…",
  upgradeInstance: "升级游戏版本…",
  revertUpgrade: "回滚升级…",
  repair: "补全游戏文件",
  delete: "删除实例",
} as const;

// ---------------------------------------------------------------- 锁定矩阵的原因

/** 禁用控件的悬停提示与菜单项 hint。 */
export const LOCK_REASON = {
  /** 新建或导入还没落盘的占位项：盘上可能还没有实例目录，打开哪个文件夹都只会报未安装。 */
  placeholderFolder: "新建的实例尚未安装完成，完成后才能打开文件夹",
  /** 打开工作子目录与改实例设置：安装、补全、改名、删除、移到别的游戏目录进行中时。 */
  work: {
    folder: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能打开",
      renaming: "正在重命名此实例，完成后才能打开",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能打开",
      cloning: "正在复制此实例，完成后才能打开",
    },
    settings: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能更改设置",
      renaming: "正在重命名此实例，完成后才能更改设置",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能更改设置",
      cloning: "正在复制此实例，完成后才能更改设置",
    },
    checkUpdates: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能检查更新",
      renaming: "正在重命名此实例，完成后才能检查更新",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能检查更新",
      cloning: "正在复制此实例，完成后才能检查更新",
    },
    /** 更新检查设置与确认更新预览。 */
    mods: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能改动 Mod",
      renaming: "正在重命名此实例，完成后才能改动 Mod",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能改动 Mod",
      cloning: "正在复制此实例，完成后才能改动 Mod",
    },
  },
  /** 导出整合包：读的是此刻的文件，游戏运行、存档备份与 Mod 改动不挡；会挪走或重写整个目录的事挡。带上存档另看 savesInGame、savesBackingUp。 */
  export: {
    placeholder: "新建的实例尚未安装完成，完成后才能导出",
    installing: "安装任务正在写入此实例的文件夹，完成后才能导出",
    renaming: "正在重命名此实例，完成后才能导出",
    deleting: "正在删除此实例",
    moving: "实例正在移动到其他游戏目录，完成后才能导出",
    cloning: "正在复制此实例，完成后才能导出",
    broken: "实例文件不完整，修复后才能导出",
    savesInGame: "游戏运行时存档随时写入，游戏退出后才能打包存档",
    savesBackingUp: "正在备份或恢复存档，完成后才能打包存档",
  },
  /** 移到别的游戏目录：活动与基底的锁走 lockReason，这里是它管不到的两种。 */
  move: {
    placeholder: "新建的实例尚未安装完成，完成后才能移动",
    broken: "实例文件不完整，修复后才能移动",
  },
  /** 复制：活动的锁走 lockReason，这里是它管不到的两种。 */
  clone: {
    placeholder: "新建的实例尚未安装完成，完成后才能复制",
    broken: "实例文件不完整，修复后才能复制",
  },
  /** 升级游戏版本：活动的锁走 lockReason，这里是它管不到的两种。 */
  upgrade: {
    placeholder: "新建的实例尚未安装完成，完成后才能升级",
    broken: "实例文件不完整，修复后才能升级",
  },
  /**
   * 后端说补全修不好的损坏实例：导出、移动与进入存档的 broken 那句都承诺修复后就能做，对它兑现不了，改为写明后端给的原因。
   * 原因原样接在末尾，它可能已带句末标点或跟着一句提示，不改写也不补句号。版本 JSON 读不出来的不用它：文件可能完好，直接用后端原因。
   */
  unrepairable: (reason: string) => `实例文件不完整，无法通过补全修复：${reason}`,
} as const;

// ---------------------------------------------------------------- 移到其他游戏目录

export const MOVE_COPY = {
  title: "移动到其他游戏目录",
  subtitle: (name: string) => `「${name}」将连同存档备份整体移动`,
  targetsLabel: "目标游戏目录",
  unavailable: "当前无法访问此位置",
  noOthers: "尚未记录其他游戏目录。请选择一个文件夹作为目标。",
  pickFolder: "选择其他文件夹…",
  pickTitle: (name: string) => `选择「${name}」的目标文件夹`,
  pickError: "无法打开文件夹选择对话框",
  /** 选的文件夹还不在游戏目录列表里。 */
  pickedNew: "移动后将添加到游戏目录列表",
  /** 选的正是当前所在的游戏目录：列表里不列它，选出来时照样交给预检报出原因。 */
  pickedCurrent: "当前所在的游戏目录",
  checking: "正在检查目标位置…",
  previewError: "无法检查目标位置",
  retry: "重试",
  instance: "实例",
  instanceValue: (bytes: number, files: number) => `${formatBytes(bytes)} · ${files} 个文件`,
  backups: "存档备份",
  backupsValue: (count: number, bytes: number) => (count === 0 ? "无备份" : `${count} 份 · ${formatBytes(bytes)}`),
  shared: "补齐的共用文件",
  sharedValue: (files: number, bytes: number) => (files === 0 ? "目标中已齐全" : `${files} 个 · ${formatBytes(bytes)}`),
  bases: "一并移动的版本",
  reused: "目标中已有的版本",
  write: "需写入目标盘",
  free: "目标盘剩余",
  sameVolume: "两个游戏目录位于同一个盘，实例与存档备份将直接移动，无需额外占用空间。",
  crossVolume: "目标位于另一个盘：实例与存档备份将先复制到目标，逐个文件校验无误后，再永久删除原文件，不移至回收站。",
  notIsolated: "此实例未开启版本隔离。存档、Mod 与游戏设置位于原游戏目录根下，与其他实例共用，不随实例移动。",
  missingInSource: (n: number) => `原游戏目录中也缺少 ${n} 个共用文件，移动后首次启动时将下载补齐。`,
  pinned: "移动后该实例将从侧栏取消固定。",
  blockedTitle: "当前无法移动",
  renameAction: "重命名实例",
  cancel: "取消",
  confirm: "移动实例",
  needTarget: "请选择目标游戏目录",
  checkingReason: "正在检查目标位置",
  previewFailedReason: "目标位置检查失败。请重试后再移动",
  blockedReason: "请先解决上方列出的问题",
} as const;

// ---------------------------------------------------------------- 导出整合包

export const EXPORT_COPY = {
  title: "导出整合包",
  subtitle: (name: string, mcVersion: string | null, loader: string | null) => {
    const head = mcVersion === null ? `「${name}」` : `「${name}」· ${mcVersion}`;
    return loader === null ? head : `${head} · ${loader}`;
  },
  reading: "正在读取 Mod 与配置…",
  /** 读取中主按钮的禁用原因：悬停提示里是一句原因，不带进行中的省略号。 */
  readingReason: "正在读取 Mod 与配置",
  retry: "重试",
  cancel: "取消",
  submit: "导出整合包",
  needName: "请填写名称",
  needVersion: "请填写版本号",
  nameLabel: "名称",
  versionLabel: "版本号",
  summaryLabel: "简介",
  summaryPlaceholder: "一句话介绍此整合包",
  bundleTitle: "一起打包",
  extra: {
    config: "配置文件（config）",
    defaultconfigs: "默认配置（defaultconfigs）",
    kubejs: "KubeJS 脚本（kubejs）",
    resourcepacks: "资源包（resourcepacks）",
    shaderpacks: "光影（shaderpacks）",
    options: "游戏选项（options.txt）",
    saves: "存档（saves）",
  },
  savesHint: "只有地图类整合包需要，体积可能很大",
  missingFolder: "实例中不存在此文件夹",
  missingOptions: "实例中不存在 options.txt",
  none: "无",
  fileStat: (files: number, bytes: number) => `${files} 个文件 · ${formatBytes(bytes)}`,
  disabledMods: (count: number) => `包含已停用的 ${count} 个 Mod`,
  disabledHint: "导入后仍为停用状态",
  statsLabel: "导出预览",
  indexedLabel: "通过 Modrinth 索引",
  indexedValue: (count: number) => `${count} 个 Mod`,
  indexedHint: "导入时从 Modrinth 下载",
  bundledLabel: "打包进文件",
  unlisted: (count: number) => `${count} 个 Mod 不在 Modrinth 上，文件将直接打包到整合包中。分享前请确认作者允许转载。`,
  showList: "查看",
  hideList: "收起",
  unlistedListLabel: "直接打包的 Mod",
  skipped: (count: number) => `${count} 个文件的名称在 Windows 上不安全，打包时将跳过`,
} as const;

// ---------------------------------------------------------------- 概览

export const OVERVIEW_COPY = {
  brokenTitle: "实例文件不完整，暂时无法启动",
  /** 后端说补全修不好：修复也起不来，不说暂时。 */
  unrepairableTitle: "实例文件不完整，无法通过补全修复",
  /**
   * 版本 JSON 读不出来（被占用、没有权限）：文件可能完好，放开占用或修好权限后重新扫描就读得出来（带着未完成标记的再修复一次），
   * 所以说暂时，也不说文件不完整。
   */
  unreadableTitle: "版本 JSON 读取失败，暂时无法启动",
  repair: "修复实例",
  repairStarted: (name: string) => `已开始补全「${name}」`,
  repairStartedBody: "进度见下载任务",
  reinstallLoaderStarted: (name: string) => `已开始重新安装「${name}」的加载器`,
  queuedTitle: "安装任务排队中",
  queuedBody: "前面的任务完成后将自动开始",
  /** 安装进度行百分数之后的那一截：百分数单独画，与旁边的进度条同一份平滑。 */
  installProgressTail: (speed: string, total: string | null) => (total === null ? ` · ${speed}` : ` · ${speed} · 共 ${total}`),
  /** 分步任务的百分比是整体进度；「共多少」只是当前这一步那批的量，放一起会被读成全部大小，所以不写。 */
  installStepProgressTail: (step: string, speed: string) => ` · ${step} · ${speed}`,
  viewTasks: "查看下载任务",
  failedTitle: (title: string) => `上次启动失败：${title}`,
  crashTitle: (relative: string) => `上次启动崩溃 · ${relative}`,
  crashBody: (label: string) => `${cluePointer([label])}，诊断中有可一键尝试的处理办法。`,
  crashBodyNoClue: "未匹配到已知原因，请对照完整日志排查。",
  crashBodyPending: "正在读取崩溃报告…",
  viewCrash: "查看诊断",

  statPlaytime: "累计游玩",
  statLastPlayed: "上次游玩",
  statMods: "Mod",
  statWorlds: "存档",
  hoursUnit: (minutes: number) => `小时 ${minutes} 分`,
  minutesUnit: "分钟",
  perWeek: (hours: string) => `平均每周 ${hours} 小时`,
  notStarted: "尚未游玩",
  underAMinute: "已游玩，不足 1 分钟",
  never: "从未",
  rememberOnLaunch: "启动一次后即开始记录",
  playUnknown: "无法读取",
  playError: (reason: string) => `无法读取游玩记录：${reason}`,
  dirError: (reason: string) => `无法读取实例目录：${reason}`,
  modsUnit: "个",
  modsVanilla: "原版不加载 Mod",
  modsOutdated: (n: number) => `${n} 个有更新`,
  modsLatest: "均为最新版本",
  modsUnknown: "无法读取 Mod 数量",
  worldsUnit: "个",
  worldsSize: (bytes: number) => `共 ${formatBytes(bytes)}`,
  worldsNone: "暂无存档",

  worldsTitle: "存档",
  worldsSubtitle: (n: number, bytes: number) => `${n} 个存档 · ${formatBytes(bytes)}`,
  worldsEmptySubtitle: "进入游戏创建世界后将显示在此处",
  openSaves: "打开存档文件夹",
  openWorld: (name: string) => `打开「${name}」所在文件夹`,
  enterWorld: (name: string) => `进入「${name}」`,
  /**
   * 「进入」不能点的原因，键与 enterWorldBlock 的字符串结论一一对应；带对象的结论（被当作基底、依赖的实例正忙、准入规则）
   * 与启动入口说同一句，分别走 INSTANCE_IN_USE_COPY.launch、LAUNCH_COPY.baseBusy 与 LAUNCH_COPY.admission。
   * broken 只给修得好的实例：整合包没导入完、补全修不好的经 ops 的 brokenBlockReason 换成各自的说法。
   */
  enterWorldBlocked: {
    installing: LAUNCH_COPY.stillInstalling,
    broken: LAUNCH_COPY.needsRepair,
    unknownVersion: "此实例的版本信息不完整",
    legacy: "1.20 之前的版本无法直接进入存档",
    moving: "实例正在移动到其他游戏目录，完成后才能启动",
    cloning: "正在复制此实例，完成后才能启动",
    backingUp: "正在备份或恢复存档，完成后才能启动",
    launching: "正在启动此实例",
    running: "游戏正在运行",
  },
  recent: "最近",
  worldNeverPlayed: "尚未进入",
  modeUnknown: "模式未知",
  worldUnreadable: "无法读取存档信息",
  expandWorlds: (n: number) => `展开其余 ${n} 个`,
  collapse: "收起",
  worldsEmptyTitle: "暂无存档",
  worldsEmptyBody: "启动游戏并创建世界后，存档将显示在此处。",
  worldsError: "无法读取存档列表",
  retry: "重试",

  infoTitle: "实例信息",
  settings: "设置",
  kvVersion: "游戏版本",
  kvLoader: "加载器",
  kvJava: "Java",
  kvMemory: "最大内存",
  kvModpack: "整合包",
  modpackNone: "无（自行组装）",
  kvCreated: "创建于",
  createdUnknown: "文件系统未记录",
  javaAutoFound: (major: number) => `自动 · Java ${major}`,
  javaAutoDownload: "自动 · 启动时下载",
  javaAutoNoDownload: "自动 · 本机未安装，自动下载已关闭",
  javaPinned: (major: number) => `Java ${major}`,
  javaPinnedMissing: "之前选择的 Java 已不在本机",
  javaGlobalPinned: (major: number) => `跟随默认 · Java ${major}`,
  javaGlobalMissing: "设置中固定的默认 Java 已不在本机",
  javaRequired: (major: number) => ` · 要求 ${major}`,
  memoryFollow: " · 跟随全局",

  modsTitle: "Mod",
  modsPartial: (total: number, shown: number) => `共 ${total} 个 · 此处展示 ${shown} 个代表`,
  modsCount: (total: number) => `共 ${total} 个`,
  manage: "管理",
  vanillaPeek: "原版实例不加载 Mod。如需安装 Sodium、JEI 等 Mod，请新建 Fabric 或 NeoForge 实例。",
  newInstance: "新建实例",
  noModsPeek: "尚未安装任何 Mod。",
  findMods: "去发现查找 Mod",
  outdatedHint: (names: readonly string[], total: number) =>
    total > names.length ? `${names.join("、")} 等 ${total} 个有新版本` : `${names.join("、")} 有新版本`,
  updateAll: "全部更新",
  modDisabledSuffix: " · 已停用",
  modsError: "读取 Mod 列表失败",

  packsTitle: "资源包与光影",
  findPacks: "去发现获取资源包与光影",
  noShader: "未启用光影",
  shaderSub: "光影 · 需要 Iris 或 OptiFine",
  shaderVanilla: "原版无法加载光影",
  shaderHint: "可在发现页安装光影",
  shaderActive: "已启用",
  noResourcePack: "未添加资源包",
  vanillaTextures: "使用原版材质",
  packOrder: (order: number) => `资源包 · 加载顺序 ${order}`,
  packInactive: "资源包 · 未启用",
  packsFoot: (loader: LoaderKind, mc: string) => `${LOADER_NAME[loader]} ${mc} 的资源可在发现页按版本筛选。`,
  packsError: "无法读取资源包与光影",
} as const;

// ---------------------------------------------------------------- 存档备份

/** 备份、导出、恢复被实例上的哪件事挡住时，「正在<活动>」里的说法。 */
export const WORLD_BLOCKER_LABEL = {
  installing: "安装",
  repairing: "修复",
  renaming: "重命名",
  deleting: "删除",
  moving: "移动到其他游戏目录",
  cloning: "复制",
  upgrading: "升级游戏版本",
  backing_up: "备份或恢复存档",
  /** 只挡恢复：导出整合包勾了存档时要读整份存档。 */
  exporting: "导出整合包",
} as const;

export const WORLD_BACKUP_COPY = {
  rowMenu: (world: string) => `「${world}」的更多操作`,
  backup: "备份存档",
  viewBackups: "查看备份",
  export: "导出存档",

  /** 启动中或游戏中：游戏开着会边写边打包，退出时又会自动备份一份。 */
  runningBackup: "游戏退出后才能备份。退出时将自动备份一份",
  /** 这一局退出时不会自动备份：不能再说「会自动备份一份」。 */
  runningBackupNoAuto: "游戏退出后才能备份",
  runningRestore: "游戏退出后才能恢复",
  blocked: (instance: string, activity: string) => `「${instance}」正在${activity}，完成后请重试`,
  worldBusy: "此存档正在备份或恢复",

  exportDialogTitle: (world: string) => `导出「${world}」`,
  /** Windows 的类型下拉原样显示过滤名，不会自己补扩展名，所以写进名字里。 */
  exportFilter: "存档压缩包（*.zip）",

  modalTitle: (world: string) => `「${world}」的备份`,
  modalSubtitle: (count: number, bytes: number) => `${count} 份 · 共 ${formatBytes(bytes)}`,
  modalSubtitleEmpty: "暂无备份",
  sharedSuffix: " · 所有共用存档的实例共享这些备份",
  kindLabel: { auto: "自动", manual: "手动" },
  /** 备份时刻：绝对日期到分钟 + 相对时间。 */
  moment: (absolute: string, relative: string) => `${absolute} · ${relative}`,
  formerName: (levelName: string) => `当时名为「${levelName}」`,
  restore: "恢复",
  restoreLabel: (moment: string) => `恢复 ${moment} 的备份`,
  remove: "删除",
  removeLabel: (moment: string) => `删除 ${moment} 的备份`,
  autoOnNote: (keep: number) => `游戏退出后将自动备份游玩过的存档。每个存档保留 ${keep} 份自动备份。`,
  autoOffNote: "自动备份已关闭，可在设置 · 游戏中开启。",
  autoSkippedNote: `「游戏启动后」已选择「关闭${APP_NAME}」，游戏退出时将不会自动备份存档。可在设置 · 常规中更改。`,
  goSettings: "去设置",
  openFolder: "打开备份文件夹",
  /** 一份备份都还没写过时备份目录还不存在，文件管理器打不开它。 */
  noFolderYet: "暂无备份，备份目录尚未创建",
  loadError: "无法读取备份列表",
  retry: "重试",
  emptyTitle: "暂无备份",
  emptyBody: "游戏退出时将自动备份游玩过的存档，也可立即备份一份。",
  /** 不会自动备份（开关关着，或落樱那时已经关了）：只剩手动这一条路。 */
  emptyBodyManual: "可立即备份一份。",
} as const;

// ---------------------------------------------------------------- Mod 管理

export const MODS_COPY = {
  search: "搜索名称、作者或文件名",
  filterLabel: "按状态筛选",
  all: "全部",
  enabled: "已启用",
  disabled: "已停用",
  outdated: "可更新",
  openFolder: "打开 mods 文件夹",
  updateAll: (n: number) => `全部更新 · ${n}`,
  checkUpdates: "检查更新",
  addMod: "添加 Mod",
  totalUnit: "个 Mod",
  partialNote: (pack: string, total: number, shown: number) =>
    `整合包「${pack}」共 ${total} 个 Mod，此处列出 ${shown} 个代表。其余由整合包统一管理、随整合包版本更新。`,
  completeNote: (enabled: number, disabled: number) => `已启用 ${enabled} 个，停用 ${disabled} 个。`,
  bannerRunning: "游戏正在运行，Mod 文件被占用。结束游戏后才能启用、停用、更新或移除。",
  bannerInstalling: "实例正在补全文件，完成后才能更改 Mod。",
  bannerMoving: "实例正在移动到其他游戏目录，完成后才能更改 Mod。",
  bannerCloning: "正在复制此实例，完成后才能更改 Mod。",
  tableLabel: "已安装的 Mod",
  colMod: "Mod",
  colVersion: "版本",
  colSource: "来源",
  colAuthor: "作者",
  colEnabled: "启用",
  colActions: "操作",
  local: "本地文件",
  localUnverifiedTip: "此文件未能与 Modrinth 或 CurseForge 上的文件对应，来源未经验证",
  dependencyOf: (name: string) => `前置 · 由 ${name} 带入`,
  updateTo: (version: string) => `可更新到 ${version}`,
  update: "更新",
  updateLabel: (name: string) => `更新 ${name}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `停用 ${name}` : `启用 ${name}`),
  toggleTip: (enabled: boolean) => (enabled ? "停用" : "启用"),
  togglePending: "上一次启停尚未完成",
  remove: (name: string) => `移除 ${name}`,
  versionUnknown: "版本未知",
  disabledToast: (name: string) => `已停用 ${name}`,
  disabledToastBody: (fileName: string) => `文件已重命名为 ${fileName}`,
  enabledToast: (name: string) => `已启用 ${name}`,
  offlineCheck: "无法检查更新：当前离线",

  vanillaTitle: "原版实例不加载 Mod",
  vanillaBody: (name: string) => `「${name}」未安装加载器。如需安装 Mod，请新建带 Fabric、Quilt 或 NeoForge 的实例。原版存档可复制到新实例中继续游玩。`,
  vanillaAction: "新建实例",
  emptyTitle: "尚未安装 Mod",
  emptyBody: "请在发现页选择 Mod，安装时选择此实例。前置将自动一并安装。",
  emptyAction: "去发现",
  noMatchTitle: "暂无符合条件的 Mod",
  noMatchQuery: (query: string, partial: boolean) =>
    `列出的 Mod 中未找到与「${query}」相关的结果。${partial ? "整合包中未列出的 Mod 不参与搜索。" : ""}`,
  noMatchFilter: "请更换筛选条件。",
  clearFilters: "清除筛选",
  errorTitle: "读取 Mod 列表失败",

  removeTitle: (name: string) => `移除 ${name}？`,
  removeBody: (fileName: string, size: number) => `${fileName}（${formatBytes(size)}）将移至回收站，需要时可从回收站还原。`,
  removeDependents: (names: readonly string[]) => `${names.join("、")} 以此 Mod 为前置，移除后可能无法加载。`,
  removeBroughtIn: (names: readonly string[]) => `由此 Mod 带入的前置 ${names.join("、")} 将保留。如不再需要，可单独移除。`,
  removeConfirm: "移除",

  ignoredFilter: "不检查更新",
  colInstalled: "安装时间",
  newTag: "新增",
  ignoredTag: "不检查更新",
  pinnedTag: "已锁定版本",
  more: (name: string) => `${name} 的更多操作`,
  ignoreUpdates: "忽略此 Mod 的更新",
  restoreUpdates: "恢复检查更新",
  localNoUpdates: "本地文件不参与更新检查",
  selectAll: "选择列出的全部 Mod",
  selectRow: (name: string) => `选择 ${name}`,

  batchSelected: (count: number) => `已选 ${count} 个`,
  batchEnable: "启用",
  batchDisable: "停用",
  batchUpdate: "更新",
  batchRemove: "移除",
  clearSelection: "取消选择",
  batchAllEnabled: "选中的 Mod 都已启用",
  batchAllDisabled: "选中的 Mod 都已停用",
  batchNoUpdates: "选中的 Mod 暂无可用更新",
  batchAllUpdating: "选中的 Mod 都已在更新",
  batchRemoveTitle: (count: number) => `移除 ${count} 个 Mod？`,
  batchRemoveBody: (count: number, size: number) => `选中的 ${count} 个文件（共 ${formatBytes(size)}）将移至回收站，需要时可从回收站还原。`,
  batchRemoveDependents: (names: readonly string[]) => `${names.join("、")} 以选中的 Mod 为前置，移除后可能无法加载。`,
  batchRemoveBroughtIn: (names: readonly string[]) => `由选中的 Mod 带入的前置 ${names.join("、")} 将保留。如不再需要，可单独移除。`,

  /** 整合包记录里的 Mod：更新整合包时按记录换回，直接删除的下次还会补回。 */
  packTag: "来自整合包",
  packTip: "由整合包提供，更新整合包时将一并更换。",
  packModifiedTip: "已单独更改。下次更新整合包时将换回整合包的版本。",
  removePackNote: "此 Mod 来自整合包，删除后下次更新整合包时将补回。如不需要，请改为停用。",
  batchRemovePackNote: (n: number) => `其中 ${n} 个来自整合包，删除后下次更新整合包时将补回。如不需要，请改为停用。`,
} as const;

// ---------------------------------------------------------------- Mod 依赖检查

export const DEPS_COPY = {
  title: "依赖检查",
  errorTitle: "无法检查依赖",
  retry: "重试",
  missingTitle: (n: number) => `缺少 ${n} 个前置`,
  missingRow: (id: string, requiredBy: readonly string[]) => `${requiredBy.join("、")} 需要 ${id}，当前未安装`,
  disabledRow: (id: string, requiredBy: readonly string[], files: readonly string[]) => `${requiredBy.join("、")} 需要 ${id}，${files.join("、")} 已停用`,
  enable: "启用",
  enableLabel: (name: string) => `启用 ${name}`,
  search: (id: string) => `搜索 ${id}`,
  repair: "安装缺少的前置",
  repairTitle: "安装缺少的前置？",
  repairLoading: "正在计算需要安装的前置…",
  repairBody: (n: number, size: number | null) => (size === null ? `将为 ${n} 个 Mod 安装以下前置。` : `将为 ${n} 个 Mod 安装以下前置，共 ${formatBytes(size)}。`),
  repairUnresolved: (ids: readonly string[]) => `${ids.join("、")} 无法自动安装。请在发现页搜索并手动安装。`,
  repairNothing: "缺少的前置均无法自动安装。请在发现页搜索并手动安装。",
  repairPlanFailed: (reason: string) => `未能计算需要安装的前置：${reason}`,
  repairClose: "关闭",
  repairConfirm: "安装",
  repairFailed: "无法安装缺少的前置",
  versionTitle: (n: number) => `${n} 个前置版本不符`,
  versionRow: (requiredBy: string, id: string, constraint: string, version: string) => `${requiredBy} 需要 ${id} ${constraint}，已安装的版本为 ${version}`,
  duplicateTitle: (n: number) => `${n} 个 Mod 存在重复`,
  duplicateRow: (id: string, files: readonly string[]) => `${id} 安装了 ${files.length} 份：${files.join("、")}`,
  orphansTitle: (n: number) => `可能不再需要的前置 · ${n}`,
  orphansBody: "这些前置随其他 Mod 一同安装。目前没有 Mod 声明依赖它们，也没有 Mod 的代码用到它们，但脚本或数据包仍可能用到。",
  removeOrphans: "移除这些前置",
  removeOrphansTitle: (n: number) => `移除 ${n} 个前置？`,
  removeOrphansBody: (names: readonly string[], size: number) => `${names.join("、")}（共 ${formatBytes(size)}）将移至回收站，需要时可从回收站还原。`,
  relationsMenu: "依赖关系",
  relationsTitle: (name: string) => `「${name}」的依赖关系`,
  requiresLabel: "前置",
  requiredByLabel: "依赖此 Mod",
  noRequires: "暂无前置",
  noRequiredBy: "暂无 Mod 依赖此 Mod",
  notInstalled: (id: string) => `${id}（未安装）`,
  disabledTag: "已停用",
} as const;

export const SOURCE_LABEL = { modrinth: "Modrinth", curseforge: "CurseForge" } as const;

/** Mod 版本的不稳定通道沿用启动器自己发布通道的叫法；正式版不标。 */
export const MOD_CHANNEL_LABEL = { beta: RELEASE_CHANNEL_LABEL.beta, alpha: RELEASE_CHANNEL_LABEL.preview } as const;

export const UPDATE_PREVIEW_COPY = {
  title: "更新 Mod",
  subtitle: "勾选要更新的 Mod。旧版本将保留，之后可在历史中回滚。",
  selectAll: "全选",
  picked: (picked: number, total: number) => `已勾选 ${picked}/${total}`,
  pick: (name: string) => `选择 ${name}`,
  versions: (from: string, to: string) => `${from} → ${to}`,
  changelog: "更新日志",
  changelogLabel: (name: string) => `${name} 的更新日志`,
  changelogFailed: "无法获取更新日志",
  changelogEmpty: "此版本未提供更新日志",
  retry: "重试",
  cancel: "取消",
  confirm: (count: number) => `更新 ${count} 个`,
  nonePicked: "请至少勾选一个 Mod",
  packNote: (n: number) => `其中 ${n} 个来自整合包，下次更新整合包时将换回整合包的版本。`,
} as const;

// ---------------------------------------------------------------- 设置

export const SETTINGS_COPY = {
  runningNote: "游戏正在运行，此处的改动将在下次启动时生效。",

  appearanceTitle: "外观",
  appearanceSubtitle: "实例卡片的背景与封面方块",
  background: "卡面背景",
  backgroundFollow: "跟随默认",
  backgroundImage: "自定义图片",
  backgroundFollowNote: (style: string) => `跟随设置中「外观」所选的默认背景，当前为「${style}」。`,
  backgroundTextureNote: "平铺封面方块的侧面材质，本机材质不可用时画渐变花瓣。",
  backgroundArtNote: "按封面方块的色调画丘陵，花瓣位置每个实例各不相同。",
  /** 「自定义图片」选中时卡面背景一行的说明；居中裁切与图片留存写在下面「背景图片」一行，这里不重复。 */
  backgroundImageOptionNote: "使用自定义图片铺满卡面，无法读取时画渐变花瓣。",
  backgroundImageTitle: "背景图片",
  backgroundImageNote: "居中裁切铺满卡面。改用其他背景时仍保留图片，切回后无需重新选择。",
  /** 设置里还记着背景图而文件找不到了；inUse 为背景此刻正用着它。 */
  backgroundImageMissing: (inUse: boolean) =>
    inUse ? "未找到图片文件，卡面暂时显示渐变花瓣。请更换或移除图片。" : "未找到图片文件，切换回「自定义图片」时需要重新选择。也可移除该图片。",
  changeImage: "更换图片",
  removeImage: "移除图片",
  block: "封面方块",
  blockNote: "显示在卡面右侧、侧栏与实例库中。",
  blockImage: "自定义图片",
  pickBlock: "选择方块",
  pickImageFailed: "无法打开选择图片的对话框",

  memoryTitle: "内存",
  memorySubtitle: "分配给 Java 虚拟机的最大内存",
  memoryMode: "内存分配方式",
  follow: "跟随全局",
  custom: "为此实例单独设置",
  memorySlider: "最大内存",
  followAuto: (summary: string) => `自动分配：${summary}`,
  followFixed: "全局固定值",
  globalSettings: "全局设置",
  belowRecommended: (summary: string) => `${summary}，当前偏少`,
  /** 被封顶时单独设得比建议值高，仍可能不到估算的需求。 */
  belowNeed: (mb: number) => `估算需要 ${formatMemory(mb)}，当前仍偏少`,
  enough: (summary: string) => `${summary}，当前足够`,
  memoryError: "无法读取本机内存",

  javaTitle: "Java 运行时",
  javaSubtitle: (mc: string, major: number) => `Minecraft ${mc} 要求 Java ${major}`,
  javaSubtitleUnknown: "未能读取此实例的版本，无法判断要求的 Java",
  javaSelect: "Java 运行时",
  javaAuto: "自动选择",
  javaAutoPick: (major: number, vendor: string) => `按版本选择，将使用 Java ${major} · ${vendor}`,
  javaAutoGlobal: "跟随全局设置中指定的 Java",
  javaAutoDownload: (major: number) => `本机未安装 Java ${major}，启动时自动下载`,
  javaOption: (major: number, vendor: string) => `Java ${major} · ${vendor}`,
  javaFitMatch: " · 匹配",
  javaFitLower: " · 版本过低",
  javaIncomplete: (version: string) => `${version} · 不完整`,
  fitMatch: (major: number) => `与要求的 Java ${major} 匹配`,
  fitHigher: (major: number) => `高于要求的 Java ${major}`,
  fitHigherBody: "新版 Java 多数情况下可运行，但旧版 Forge 与部分 Mod 将直接报错。",
  fitLower: (major: number) => `低于要求的 Java ${major}，游戏无法启动`,
  fitLowerBody: "请改用自动选择，或安装对应版本的 Java。",
  fitIncomplete: (files: readonly string[]) => `此 Java 缺少 ${files.join("、")}，可能未完整安装`,
  fitIncompleteBody: "启动时仍照常使用此 Java。如启动失败，请更换 Java 或重新安装。",
  fitDownload: (major: number) => `启动时将自动下载 Java ${major}`,
  fitDownloadBody: `将存放在${APP_NAME}的托管目录中，不影响系统中的 Java。`,
  fitNoDownload: (major: number) => `本机未安装 Java ${major}，自动下载已关闭`,
  fitNoDownloadBody: "请在全局设置中开启自动下载，或安装对应版本的 Java。",
  pinnedMissing: "之前选择的 Java 已不在本机",
  globalPinnedMissing: "设置中固定的默认 Java 已不在本机",
  fitLowerGlobalBody: "此实例跟随设置中固定的默认 Java。请将默认 Java 改回自动选择，或在上方为此实例单独选择 Java。",
  openJavaSettings: "更改默认 Java",
  useAuto: "改用自动",
  javaError: "无法读取本机的 Java 列表",
  javaRequiredError: "无法读取此版本要求的 Java",

  jvmTitle: "JVM 参数",
  jvmSubtitle: `追加在${APP_NAME}默认参数后，通常无需更改`,
  unsaved: "未保存",
  jvmInput: "JVM 参数",
  jvmPlaceholder: "例如 -XX:+UseG1GC -XX:MaxGCPauseMillis=50",
  needsJava: (major: number) => `需 Java ${major}`,
  heapOverride: "此处的 -Xmx / -Xms 将覆盖上方的内存设置",
  saveHint: "Ctrl + Enter 保存",
  restore: "放弃改动",
  saveArgs: "保存参数",
  jvmSaved: "JVM 参数已保存",
  jvmSavedBody: "下次启动生效",
  jvmCleared: `已清空，使用${APP_NAME}的默认参数`,

  windowTitle: "版本隔离与窗口",
  isolation: "版本隔离",
  isolationFollow: "跟随",
  isolationOn: "开启",
  isolationOff: "关闭",
  isolationFollowNote: (policy: string, isolated: boolean) =>
    `跟随全局：${policy}。${isolated ? "此实例独立存放存档与配置。" : "此实例与其他未隔离的实例共用存档与配置。"}`,
  isolationFollowForcedNote: (policy: string) => `跟随全局：${policy}。此实例的文件夹中已有存档或 Mod，仍单独存放。`,
  isolationOnNote: "存档、配置与资源包存放在实例自己的文件夹中。",
  isolationOffNote: "与其他未隔离的实例共用 .minecraft 下的存档与配置。",
  isolationOffForcedNote: "此实例的文件夹中已有存档或 Mod，仍单独存放。",
  resolution: "窗口分辨率",
  resolutionNote: "宽 320 到 7680、高 240 到 4320。",
  resolutionWidth: "窗口宽度",
  resolutionHeight: "窗口高度",
  pixels: "px",
  fullscreen: "全屏启动",
  fullscreenNote: "进入游戏后直接全屏，忽略上方的窗口尺寸。",

  manageTitle: "实例管理",
  nameTitle: "实例名称",
  nameNote: "显示在侧栏、实例库与启动胶囊上，也是实例文件夹的名称。",
  rename: "重命名",
  pinTitle: "固定到侧栏",
  pinNote: "固定后将以等距方块的形式常驻侧栏，可一键进入。",
  folderTitle: "实例文件夹",
  open: "打开",
  templateTitle: "设为新实例的默认设置",
  templateNote: "将本实例的 options.txt（键位、视距等）与服务器列表复制一份，新建实例时可沿用。",
  /** 已有默认设置、文件是手放进数据目录的（没有来源记录）时的第二行。 */
  templateUnknownSource: "当前默认来自数据目录中的文件",
  /**
   * 已有默认设置、记得来源实例时的第二行，按实例名拆成前后两段：实例名最长 32 字，窄列里只截它、悬停看全名，
   * 前后两段照常写全，这一行不折成两行。
   */
  templateSource: (savedAt: number | null, now: number) => ({
    before: "当前默认取自「",
    after: savedAt === null ? "」" : `」，${formatRelative(savedAt, now)}保存`,
  }),
  /** 没存过默认设置时的第二行。不说新实例会是什么样：启动前仍会补语言等几行，不隔离的实例共用 .minecraft 的设置，整合包带着自己的。 */
  templateAbsent: "暂无默认设置，新建实例时无可沿用的设置。",
  /**
   * 关了沿用时的第二行，存没存过都这样写：新建与整合包导入一律不套，再写「取自某实例」就成了假话。
   * 开关在设置的「游戏」分区，点名分区，让人找得到在哪里打开。
   */
  templateDisabled: "新建实例时沿用默认设置已关闭。可在设置的「游戏」分区开启。",
  templateError: (message: string) => `无法读取默认设置：${message}`,
  templateSave: "保存为默认",
  templateClear: "清除",
  repairTitle: "补全游戏文件",
  repairNote: "重新校验并下载缺失或损坏的原版文件、依赖库与加载器，存档不受影响。",
  repairRunning: "游戏正在运行，结束后才能补全。",
  repair: "补全",
  repairing: "进行中",
  reinstallLoaderNote: "重新运行加载器的安装流程，补全只能由安装器生成的文件。游戏版本、加载器版本、Mod、配置与存档均保持不变。",
  reinstallLoaderRunning: "游戏正在运行，结束后才能重新安装。",
  reinstallLoader: "重新安装",
  deleteTitle: "删除实例",
  deleteWorlds: (n: number) => `连同 ${n} 个存档一起移至回收站。`,
  deleteNoWorlds: "此实例没有存档，实例文件夹将移至回收站。",
  deleteRunning: "游戏正在运行，需要先结束。",
  settingsError: "无法读取实例设置",
} as const;

/** 全局版本隔离策略的说法（实例设置「跟随全局」时引用）。 */
export const ISOLATION_POLICY_LABEL = {
  disabled: "不隔离",
  mod_loaders_only: "Mod 版本隔离",
  non_release_only: "快照版本隔离",
  mod_loaders_and_non_release: "Mod 与快照版本隔离",
  all: "全部版本隔离",
} as const;

export const JVM_PRESET_LABEL = {
  g1: "G1 回收器",
  zgc: "分代 ZGC",
  pretouch: "预分配内存",
  utf8: "UTF-8 编码",
} as const;

// ---------------------------------------------------------------- 日志与历史

export const LOGS_COPY = {
  consoleTitle: "启动日志",
  live: (phase: string) => `实时 · ${phase}`,
  sessionEnded: "本次会话 · 已结束",
  lastLaunch: (relative: string, crashed: boolean) => `最近一次启动 · ${relative}${crashed ? " · 以崩溃结束" : ""}`,
  noRecord: "暂无启动记录",
  levelFilter: "按级别筛选",
  sourceFilter: "按来源筛选",
  noLinesForFilter: "当前筛选下暂无日志行",
  emptyTitle: "暂无日志",
  emptyBody: "游戏启动后，此处将实时滚动显示输出，并在游戏结束后保留完整日志。",
  noOutputTitle: "本次游戏未记录输出",
  noOutputBody: `${APP_NAME}在本次游戏中途退出，此后的输出未在此处记录。游戏自身的日志位于 logs 文件夹中。`,
  error: "无法读取上次的日志",
  retry: "重试",

  historyTitle: "变更历史",
  historySubtitle: (n: number, rollbackable: number) => `${n} 条记录 · ${rollbackable} 条可回滚`,
  historyEmptySubtitle: "安装、更新、移除都将记录在此处",
  historyEmptyTitle: "暂无变更",
  historyEmptyBody: "安装 Mod、更新、移除后，每一步都将留下记录。更新可一键回滚。",
  historyError: "无法读取变更历史",
  reverted: "已回滚",
  rollbackTo: (version: string) => `回滚到 ${version}`,
  rollback: "回滚",
  showEarlier: (n: number) => `显示更早的 ${n} 条`,
  installOne: (name: string) => `安装 ${name}`,
  installMany: (name: string, n: number) => `安装 ${name} 等 ${n} 个文件`,
  updateOf: (name: string) => `更新 ${name}`,
  removeOne: (name: string) => `移除 ${name}`,
  removeMany: (name: string, n: number) => `移除 ${name} 等 ${n} 个文件`,
  rollbackOf: (name: string) => `回滚 ${name}`,
  rollbackUnknown: "回滚一次更新",
  moreFiles: (n: number) => `+${n}`,
} as const;

export const HISTORY_KIND_LABEL = {
  install: "安装",
  update: "更新",
  remove: "移除",
  rollback: "回滚",
} as const;

// ---------------------------------------------------------------- 崩溃诊断

export const CRASH_PAGE_COPY = {
  copyPath: "复制报告路径",
  fullLog: "完整日志",
  clueCount: (n: number) => `找到 ${n} 条线索`,
  clueTail: (labels: readonly string[]) => `，${cluePointer(labels)}`,
  stale: (relative: string) => `${joinMixed("这是", relative, "的崩溃")}，此后已正常启动过。`,
  runningAgain: "游戏正在运行。如再次崩溃，此处将显示新的诊断。",
  /** 会话日志是默认来源，不写来源名；其余来源写在行号前。 */
  matchedLine: (line: number, source: Exclude<keyof typeof CRASH_SOURCE_LABEL, "exit_code">) =>
    source === "session_log" ? `命中的日志行 · 第 ${line} 行` : `命中的日志行 · ${CRASH_SOURCE_LABEL[source]} 第 ${line} 行`,
  exitCodeLine: (code: number, hex: string) => `退出码 ${code}（${hex}）`,
  scannedTitle: "参与扫描的文件",
  copyScannedPath: "复制路径",
  warningsTitle: "本次启动时的提醒",

  fixesTitle: "一键尝试",
  fixesSubtitle: "按线索推荐，改动均可随时改回",
  undo: "撤销",
  compareLog: "对照完整日志",
  compareLogNote: "线索不足时，崩溃前的警告中往往能找到更早的源头。",
  open: "打开",
  switchJava: (major: number) => `切换到 Java ${major}`,
  downloadJava: (major: number) => `下载 Java ${major}`,
  javaNote: (major: number) => `将此实例的 Java 固定为本机的 Java ${major}`,
  javaDownloadNote: (major: number) => `本机未安装 Java ${major}，下载后此实例固定使用它`,
  javaDone: (major: number) => `已改为 Java ${major}，下次启动生效`,
  javaValue: (major: number) => `Java ${major}`,
  javaQueued: "已加入下载队列，下载后此实例固定使用它",
  enabledDone: (name: string) => `已启用 ${name}，下次启动生效`,
  disabledToast: (names: string) => `已停用 ${names}`,
  enabledToast: (names: string) => `已启用 ${names}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `停用 ${name}` : `启用 ${name}`),
  memoryDone: (mb: number) => `已调整为 ${formatMemory(mb)}，下次启动生效`,
  memoryInJvmArgsNote: "本次游戏的最大内存由 JVM 参数中的 -Xmx 指定，不受内存设置控制",
  java64Done: "已改为自动选择 Java，下次启动生效",
  java64Note: "本次使用的是 32 位 Java，无法分配这么多内存",
  jvmArgsNote: "自定义 JVM 参数位于实例设置中，请更正或删除有误的一项",
  enableMod: (name: string) => `启用 ${name}`,
  enableModNote: "日志指向的前置已安装，但处于停用状态",
  searchMod: (detail: string) => `搜索 ${detail}`,
  searchModNote: "在发现页查找该前置，安装目标预选为此实例",
  searchProviderNote: "在发现页查找该语言支持库，安装目标预选为此实例",
  findOnDiscover: "在发现页查找",
  findOnDiscoverNote: "在发现页查找缺失的前置，安装目标预选为此实例",
  findModVersionNote: "在发现页查找适配此实例的版本，安装目标预选为此实例",
  viewMods: "查看 Mod",
  viewModNote: (name: string) => `其他 Mod 依赖 ${name} 才能启动，请在 Mod 页更新，不建议停用`,
  disableMod: (name: string) => `停用 ${name}`,
  disableOptifine: "停用 OptiFine",
  disableModNote: "先停用再启动一次，查看问题是否仍存在",
  keepLatest: "只保留最新版本",
  keepLatestNote: (n: number) => `停用其余 ${n} 个同 id 的文件（重命名为 .disabled，不删除）`,
  disabledDone: (n: number) => `已停用 ${n} 个文件`,
  repairNote: "重新校验原版文件与依赖库，替换损坏的部分，存档不受影响。",
  repairDone: "正在补全，进度见下载任务",
  changeGameDir: "更换游戏目录",
  renameInstance: "重命名实例",
  changeGameDirNote: "游戏目录路径中包含中文或特殊字符",
  driverSteps: "查看处理办法",
  driverNote: "无法自动修复，请按以下三步排查",
  driverStep1: "到显卡厂商官网更新驱动",
  driverStep2: "打开 Windows 图形设置（Windows 10：设置 → 系统 → 显示 → 图形设置；Windows 11：设置 → 系统 → 屏幕 → 显示卡），将 java.exe 设为「高性能」",
  copyJava: "复制 java.exe 路径",
  switchGpu: "改用独立显卡",
  // 副标题单行截断，显卡名字太长放不下，写进完成后的通知里
  gpuNote: "游戏可能运行在核显上",
  gpuDone: "已改用独立显卡，下次启动生效",
  gpuToast: "已改用独立显卡",
  gpuToastBody: (highPerformance: string) =>
    // 关掉开关只是以后不再写，已经写进 Windows 的那一条要另外改回，办法写在设置的显卡卡片里
    `下次启动游戏时将使用 ${highPerformance}。如需改回，请查看设置 ${SETTINGS_SECTION_LABEL.java} 分区的「${GPU_COPY.title}」。`,
  memoryItem: "内存",
  javaItem: "Java",

  suspectsTitle: "日志指向的 Mod",
  suspectsSubtitle: "规则命中只是线索，不代表问题出在该 Mod",
  suspectsNone: "本次日志未指向具体的 Mod。",
  noFileName: "日志中未包含文件名",
  notInList: "不在列表中",
  disabledTag: "已停用",
  suspectDisabledBody: "再启动一次，查看问题是否仍存在",

  emptyTitle: "暂无崩溃记录",
  emptyBody: "最近的启动均已正常退出。如发生崩溃，此处将列出诊断摘要、命中的日志行、日志指向的 Mod，以及可一键尝试的修复。",
  viewLogs: "查看启动日志",
  error: "无法读取崩溃报告",
  /** 一键尝试与「日志指向的 Mod」要按这几样推，哪一样读不出来就照实说哪一样。 */
  readError: {
    settings: SETTINGS_COPY.settingsError,
    memory: SETTINGS_COPY.memoryError,
    javaList: SETTINGS_COPY.javaError,
    javaRequired: SETTINGS_COPY.javaRequiredError,
    mods: "无法读取 Mod 列表",
    gpu: GPU_COPY.readFailed,
  },
  retry: "重试",
} as const;

/** 崩溃页「排查是哪个 Mod」卡：在实例副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。 */
export const BISECT_COPY = {
  title: "排查是哪个 Mod",
  subtitle: "在实例副本上分批停用 Mod 并反复试跑，原实例不受影响",

  // ---- 开始前
  intro: "逐批停用 Mod 并反复启动副本，找出引起本次启动崩溃的最小一组 Mod。",
  estimate: (mods: number, rounds: number) => `已启用 ${mods} 个 Mod，预计约 ${rounds} 轮`,
  lateCrash: "本次崩溃发生在启动 5 分钟后，可能是进入存档后才出现的问题。排查只能复现启动阶段的崩溃。",
  start: "开始排查",
  /** 开始按钮置灰的原因。 */
  blocked: {
    loading: "此实例正在启动，游戏退出后才能排查",
    running: "此实例正在运行，游戏退出后才能排查",
    otherLoading: (name: string) => `「${name}」正在启动，启动完成后才能排查`,
    otherRunning: (name: string) => `「${name}」正在运行，游戏退出后才能排查`,
    otherBisect: (name: string) => `「${name}」正在排查崩溃，同一时间只能进行一次排查`,
    otherDirBisect: (name: string) => `其他游戏目录中的「${name}」正在排查崩溃，同一时间只能进行一次排查`,
    noEnabledMods: "此实例没有已启用的 Mod",
    work: {
      installing: "安装任务正在写入此实例的文件夹，完成后才能排查",
      renaming: "正在重命名此实例，完成后才能排查",
      deleting: "正在删除此实例",
      moving: "实例正在移动到其他游戏目录，完成后才能排查",
      cloning: "正在复制此实例，完成后才能排查",
    },
  },

  // ---- 开始确认
  confirmTitle: (name: string) => `排查「${name}」的崩溃？`,
  confirmLabel: "开始排查",
  confirmCopy: "排查在实例的副本上进行，原实例的文件不会改动。",
  confirmWindows: "期间游戏窗口将反复打开、关闭，请勿操作。",
  // 不写「副本中不含账户令牌」：不隔离的实例与别的启动器共用游戏目录时，那些启动器放在目录根下的账户文件会被一并复制
  confirmOffline: "试跑以离线身份启动，不使用已登录的账户。",
  confirmDuration: (rounds: number) => `预计约 ${rounds} 轮，总时长约为 ${rounds} 次启动游戏的时间。可随时停止。`,
  confirmDurationUnknown: "总时长约为若干次启动游戏的时间，取决于 Mod 的数量。可随时停止。",

  // ---- 进行中
  preparing: "正在准备…",
  copying: "正在复制实例…",
  copyProgress: (copied: number, total: number) => `已复制 ${formatBytes(copied)}，共 ${formatBytes(total)}`,
  copyLabel: "复制实例",
  trialTitle: (index: number, kind: BisectTrialKind) => `第 ${index} 轮 · ${TRIAL_KIND_LABEL[kind]}`,
  trialScope: (enabled: number, suspects: number, running: boolean) =>
    `启用 ${enabled} 个 Mod · 嫌疑范围 ${suspects} 个 · ${running ? "游戏正在运行" : "正在启动游戏…"}`,
  between: "正在准备下一轮…",
  cleaning: "正在删除副本…",
  trialsDone: (n: number) => `已完成 ${n} 轮`,
  stop: "停止排查",
  stopping: "正在停止…",

  // ---- 结论
  foundTitle: (n: number) => `找到 ${n} 个引起崩溃的 Mod`,
  foundVerified: "停用以下 Mod 后复跑，游戏不再崩溃。",
  foundUnverified: "停用以下 Mod 后复跑仍未通过，结论可能有误。请到 Mod 页逐个停用排查。",
  culprits: "引起崩溃的 Mod",
  dependents: "依赖它们的 Mod，将一并停用",
  disable: "停用这些 Mod",
  disableTitle: (n: number) => `停用 ${n} 个 Mod？`,
  disableList: (names: readonly string[]) => `将停用：${names.join("、")}。`,
  disableBody: "文件将重命名为 .disabled，不会删除。停用后可在 Mod 页重新启用。",
  disableConfirm: "停用",
  disabledNote: (n: number) => `已停用 ${n} 个 Mod，下次启动生效`,
  undo: "撤销",
  narrowedTitle: (n: number) => `嫌疑范围已缩小到 ${n} 个 Mod`,
  narrowedBody: "排查轮数已用完，问题出在以下 Mod 之中。请到 Mod 页逐个停用排查。",
  suspects: "嫌疑范围",
  goMods: "前往 Mod 页",
  notReproducedTitle: "副本中未复现崩溃",
  notReproducedBody: "启用全部 Mod 时副本正常启动。崩溃可能与存档或服务器有关，也可能是偶发。",
  notModRelatedTitle: "崩溃与 Mod 无关",
  notModRelatedBody: "停用全部 Mod 后仍然崩溃。请按左侧的线索检查显卡驱动、Java 与内存。",
  windowClosedTitle: "排查已中止",
  windowClosedBody: "试跑中的游戏窗口被关闭，排查停在此处。如需继续，请重新排查，排查期间请勿操作游戏窗口。",
  memoryNote: "试跑中出现过内存不足。此类崩溃在停用任意较大的 Mod 后都可能暂时消失，请先按线索调整内存。",
  rerun: "重新排查",
  trialsToggle: (n: number) => `各轮记录 · ${n} 轮`,
  trialIndex: (index: number) => `第 ${index} 轮`,
  trialEnabled: (n: number) => `启用 ${n} 个`,
  trialDuration: (ms: number) => formatElapsed(ms),
  noClues: "无线索",
  logsDir: "试跑日志",
  logsDirNote: `下次排查开始或下次打开${APP_NAME}时删除`,
  copyLogsDir: "复制日志目录",

  // ---- 失败
  failedTitle: "排查失败",
  retry: "重试",
  dismiss: "关闭",

  // ---- 外层统一错误处理的标题
  startError: "无法开始排查",
  stopError: "无法停止排查",
  disableError: "无法停用 Mod",
  enableError: "无法启用 Mod",
} as const;

export const TRIAL_KIND_LABEL: Readonly<Record<BisectTrialKind, string>> = {
  baseline: "复现确认",
  no_mods: "全部停用",
  search: "二分排查",
  verify: "复跑确认",
};

export const VERDICT_LABEL: Readonly<Record<BisectVerdict, string>> = {
  reproduced: "复现",
  passed: "通过",
  other_failure: "其他崩溃",
};
