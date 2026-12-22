// 实例详情页文案的简体中文源表：标签页、头图、锁定原因、移动、导出整合包、概览与存档备份。只放文字：字符串，或只做插值的函数。
// 插值一律经 domain/format 格式化；产品名取自 app-info。

import { LOADER_NAME } from "../../copy/common";
import { cluePointer } from "../../copy/crash";
import { formatBytes, formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import { APP_NAME } from "../../lib/app-info";

export const PAGE_COPY = {
  tabsLabel: "实例详情",
  liveBadge: "实时",
  updatesBadge: (n: number) => `${n} 更新`,
} as const;

// ---------------------------------------------------------------- 头图

export const HERO_COPY = {
  eyebrowVanilla: "原版实例",
  eyebrowModded: "自建 Mod 实例",
  /** 版本信息读不出来，说不出是原版还是装了加载器：与实例库的加载器标签同一个说法。 */
  eyebrowUnrecognized: "未识别",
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
  /** 中断的是改用整合包的配置时回到中断前：换回的是改用之前的配置，不说成回滚。 */
  restoringConfig: (pct: string) => `恢复配置中 ${pct}`,
  /** 不知道中断的是哪种整合包操作时继续完成或回到中断前：分不出方向，不说成更新或回滚。 */
  processing: (pct: string) => `处理中 ${pct}`,
  /** 安装、更新、回滚或升级的下载在下载任务页或下载快览里暂停着，不分是哪一种任务。 */
  paused: (pct: string) => `已暂停 ${pct}`,
  installingQueued: "等待安装",
  /**
   * 后端报告实例的存档正被占着：备份、恢复、导出（游戏退出后的自动备份也算），以及导入、复制存档与切换隔离时带走存档。
   * 前端分不清是哪一种，所以不说具体动作。
   */
  backingUp: "正在处理存档…",
  /** 实例正在移到别的游戏目录，排着的移动任务也算。 */
  moving: "正在移动到其他游戏目录…",
  /** 实例正在被复制，排着的复制任务也算。 */
  cloning: "正在复制…",
  /** 升级游戏版本进行中，安装标签换成这一句。 */
  upgrading: (pct: string) => `升级中 ${pct}`,
  lastCrash: "上次崩溃",
  /** 整合包的当前版本已被平台撤下，或被平台标记为恶意代码；详情在概览的整合包卡。 */
  packTakenDown: "版本已撤下",
  packMalware: "版本已标记为恶意",
  pin: "固定到侧栏",
  unpin: "从侧栏取消固定",
  openFolder: "打开实例文件夹",
  exportModpack: "导出整合包…",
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
    savesBackingUp: "正在处理存档，完成后才能打包存档",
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
  /** 为原版实例安装加载器：底下是升级任务，同样两种，说的是安装加载器。 */
  addLoader: {
    placeholder: "新建的实例尚未安装完成，完成后才能安装加载器",
    broken: "实例文件不完整，修复后才能安装加载器",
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
  subtitle: (name: string) => `连同存档备份整体移动「${name}」`,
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
  previewError: (reason: string) => `无法检查目标位置：${reason}`,
  retry: "重试",
  instance: "实例",
  instanceValue: (bytes: number, files: number) => `${formatBytes(bytes)} · ${files} 个文件`,
  backups: "存档备份",
  backupsValue: (count: number, bytes: number) => (count === 0 ? "无备份" : `${count} 份 · ${formatBytes(bytes)}`),
  shared: "补齐的共用文件",
  sharedValue: (files: number, bytes: number) => (files === 0 ? "目标中已齐全" : `${files} 个 · ${formatBytes(bytes)}`),
  bases: "一并移动的版本",
  reused: "目标中已有的版本",
  /** 上面两行的值：版本 id 列成一行。 */
  versions: (ids: readonly string[]) => ids.join("、"),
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
  subtitle: (name: string, mcVersion: string | null, loader: string | null) => [name, mcVersion, loader].filter((part) => part !== null).join(" · "),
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
    scripts: "CraftTweaker 脚本（scripts）",
    datapacks: "全局数据包（datapacks）",
    resourcepacks: "资源包（resourcepacks）",
    shaderpacks: "光影（shaderpacks）",
    tacz: "TaCZ 枪包（tacz）",
    options: "游戏选项（options.txt）",
    saves: "存档（saves）",
  },
  savesHint: "只有地图类整合包需要，体积可能很大",
  missingFolder: "实例中不存在此文件夹",
  missingOptions: "实例中不存在 options.txt",
  /** TaCZ 自己会建 tacz 文件夹并写入默认枪包，只说文件夹不存在不对；只有直接放着的 zip 会打包。 */
  missingGunPacks: "实例中不存在 zip 格式的枪包",
  none: "无",
  fileStat: (files: number, bytes: number) => `${files} 个文件 · ${formatBytes(bytes)}`,
  disabledMods: (count: number) => `包含已停用的 ${count} 个 Mod`,
  disabledHint: "导入后仍为停用状态",
  statsLabel: "导出预览",
  indexedLabel: "导入时从 Modrinth 下载",
  indexedValue: (count: number) => `${count} 个 Mod`,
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
  /** 后端说的原因，带改名目标时是连着的几句：英文补上句末的句号。 */
  unrepairableBody: (reason: string) => reason,
  /**
   * 版本 JSON 读不出来（被占用、没有权限）：文件可能完好，放开占用或修好权限后重新扫描就读得出来（带着未完成标记的再修复一次），
   * 所以说暂时，也不说文件不完整。
   */
  unreadableTitle: "版本 JSON 读取失败，暂时无法启动",
  /** 上一条的正文：后端给的原因（已补好句末标点）之后接一句怎么恢复。 */
  unreadableBody: (reason: string, hint: string) => `${reason}${hint}`,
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
  modsUnrecognized: "加载器未识别",
  modsOutdated: (n: number) => `${n} 个有更新`,
  // 认不出来源、设为忽略更新的 Mod 也算查过、只是报不出更新，所以只说没发现，不说都是最新
  modsLatest: "未发现可用更新",
  modsUnknown: "无法读取 Mod 数量",
  worldsUnit: "个",
  worldsSize: (bytes: number) => `共 ${formatBytes(bytes)}`,
  worldsNone: "暂无存档",

  worldsTitle: "存档",
  worldsSubtitle: (n: number, bytes: number) => `${n} 个存档 · ${formatBytes(bytes)}`,
  openSaves: "打开存档文件夹",
  openWorld: (name: string) => `打开「${name}」所在文件夹`,
  enterWorld: (name: string) => `进入「${name}」`,
  /** 「进入」不能点的原因，键是 enterWorldBlock 的字符串结论；与启动入口说同一句的几种不在这里，见 OverviewTab 的 enterWorldReason。 */
  enterWorldBlocked: {
    unknownVersion: "此实例的版本信息不完整",
    legacy: "1.20 之前的版本无法直接进入存档",
    moving: "实例正在移动到其他游戏目录，完成后才能启动",
    cloning: "正在复制此实例，完成后才能启动",
    backingUp: "正在处理存档，完成后才能启动",
    launching: "正在启动此实例",
    running: "游戏正在运行",
  },
  recent: "最近",
  worldNeverPlayed: "尚未进入",
  /** 游戏模式，各语言用游戏自己的译名。 */
  mode: { survival: "生存", creative: "创造", adventure: "冒险", spectator: "旁观", hardcore: "极限" },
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
  vanillaPeek: "原版实例不加载 Mod。如需安装 Sodium、JEI 等 Mod，请为此实例安装加载器。",
  /** 只装着 OptiFine 或 LiteLoader 的实例：装不了别的加载器。 */
  externalPeek: (loader: string) => `此实例已安装 ${loader}，无法再安装其他加载器。如需安装 Sodium、JEI 等 Mod，请新建带加载器的实例。`,
  /** 版本信息读不出来的实例：原因与出路在上面的损坏横幅里，这里只说 Mod 为什么列不出来。 */
  unrecognizedPeek: "无法识别加载器，因此无法列出 Mod。",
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
  shaderInstalled: (count: number) => `已添加 ${count} 个光影，均未启用`,
  shaderActive: "已启用",
  noResourcePack: "未添加资源包",
  vanillaTextures: "使用原版材质",
  /** 启用的资源包按优先级从上往下排，与「资源」标签一致，不另写序号。 */
  packEnabled: "资源包 · 已启用",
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
  /** 后端以 backing_up 占着存档或前端排着存档任务：备份、导出、恢复、导入、复制存档与切换隔离都算，分不清是哪一种。 */
  backing_up: "处理存档",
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
  worldBusy: "正在处理此存档",

  exportDialogTitle: (world: string) => `导出「${world}」`,
  /** Windows 的类型下拉原样显示过滤名，不会自己补扩展名，所以写进名字里。 */
  exportFilter: "存档压缩包（*.zip）",

  modalTitle: (world: string) => `「${world}」的备份`,
  modalSubtitle: (count: number, bytes: number) => `${count} 份 · 共 ${formatBytes(bytes)}`,
  modalSubtitleEmpty: "暂无备份",
  sharedSuffix: " · 所有共用存档的实例共享这些备份",
  kindLabel: { auto: "自动", manual: "手动" },
  /** 备份时刻的绝对日期到分钟。 */
  dateTime: (date: string, time: string) => `${date} ${time}`,
  /** 备份时刻：绝对日期到分钟 + 相对时间。 */
  moment: (absolute: string, relative: string) => `${absolute} · ${relative}`,
  formerName: (levelName: string) => `当时名为「${levelName}」`,
  restore: "恢复",
  restoreLabel: (moment: string) => `恢复 ${moment} 的备份`,
  remove: "删除",
  removeLabel: (moment: string) => `删除 ${moment} 的备份`,
  autoOnNote: (keep: number) => `游戏退出后将自动备份游玩过的存档。每个存档保留 ${keep} 份自动备份。`,
  autoOffNote: "自动备份已关闭，可在「设置 · 存储与目录」中开启。",
  autoSkippedNote: `「游戏启动后」已选择「关闭${APP_NAME}」，游戏退出时将不会自动备份存档。可在「设置 · 常规」中更改。`,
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

/** 存档的导入、复制、重命名与移到回收站。 */
export const WORLD_OPS_COPY = {
  importMenu: "导入存档",
  importArchive: "从压缩包导入",
  importFolder: "从文件夹导入",
  copy: "复制存档",
  rename: "重命名",
  trash: "移至回收站",
  /** 启动中或游戏中：导入、复制、重命名与移到回收站都要等游戏退出。 */
  runningManage: "游戏退出后才能管理存档",

  importTitle: "导入存档",
  /** 副标题：选中的压缩包或文件夹的名称。 */
  importSource: (name: string) => `来自 ${name}`,
  /** 拖进窗口的存档可以改放进别的实例：实例下拉的标签。 */
  importTarget: "导入到",
  scanning: "正在查找存档…",
  /** 来源里只有一个存档时不列勾选表，写一句要导入的是哪个。 */
  importOne: (name: string, size: string) => `将导入存档「${name}」（${size}）。`,
  importConfirm: "导入",
  /** 后端就位时给重名的文件夹加序号；只在勾选的真与已有存档重名、或勾选的几个彼此同名时提一句。 */
  numberedOnCollision: "已有同名的存档文件夹，导入的存档将在名称后加序号，不覆盖已有存档。",
  copyNumberedOnCollision: "目标实例中已有同名的存档文件夹，复制的存档将在名称后加序号，不覆盖已有存档。",
  nonePicked: "请至少勾选一个存档",
  scanningReason: "正在查找存档",
  scanFailedReason: "无法读取所选的压缩包或文件夹",
  retry: "重试",
  cancel: "取消",

  copyTitle: "复制存档",
  copySubtitle: (instance: string) => `从「${instance}」复制`,
  copyTarget: "复制到",
  /** 目标下拉里的本实例。 */
  thisInstance: (instance: string) => `${instance}（此实例）`,
  copyConfirm: "复制",
  /** 复制进同一个存档文件夹（本实例，或与本实例共用存档的实例）：勾选的存档本身就在目标里，一定重名。 */
  copySameSavesNumbered: "复制的存档将在名称后加序号，不覆盖原存档。",
  /** 目标与本实例都不隔离：复制进的就是同一个存档文件夹。 */
  sharedSaves: (target: string) => `「${target}」与此实例均未开启版本隔离，共用同一个存档文件夹。复制的存档将同时出现在两个实例中。`,

  /** 存档由比目标实例更新的游戏版本保存过：只有一个时点名，几个时写个数。 */
  newerOne: (world: string, saved: string, version: string) => `「${world}」由 ${saved} 保存，目标实例为 ${version}。在较旧的版本中打开可能损坏存档。`,
  newerSome: (count: number, version: string) => `勾选的存档中有 ${count} 个由比 ${version} 更新的版本保存。在较旧的版本中打开可能损坏存档。`,

  renameTitle: "重命名存档",
  renameLabel: "存档名称",
  renameHint: "只更改游戏中显示的名称，存档文件夹名不变。",
  renameConfirm: "重命名",
  nameEmpty: "请输入存档名称",
  nameTooLong: (max: number) => `存档名称最多 ${max} 个字符`,
  nameControlChar: "存档名称中不能包含换行等控制字符",
} as const;

/** 存档行菜单的「数据包…」与数据包弹窗。名称、说明与图标取自包里的 pack.mcmeta 与 pack.png。 */
export const DATA_PACK_COPY = {
  menu: "数据包…",
  modalTitle: (world: string) => `「${world}」的数据包`,
  modalSubtitle: (count: number, bytes: number) => `${count} 个 · 共 ${formatBytes(bytes)}`,
  modalSubtitleEmpty: "暂无数据包",
  loadError: "无法读取数据包",
  retry: "重试",
  emptyTitle: "暂无数据包",
  emptyBody: "可在发现页安装数据包，也可从本地添加 .zip 文件。",
  /** 存档没被 1.13 及以后的游戏打开过，level.dat 里没有启用状态。 */
  unrecorded: "此存档尚未记录数据包的启用状态，暂时无法启用或停用。请先在游戏中进入一次此存档。",
  folderPack: "文件夹",
  metaMissing: "缺少 pack.mcmeta，游戏不会加载此数据包",
  metaUnreadable: (reason: string) => `无法解析 pack.mcmeta，游戏不会加载此数据包：${reason}`,
  updateTo: (version: string) => `可更新到 ${version}`,
  update: "更新",
  updateLabel: (name: string) => `更新 ${name}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `停用 ${name}` : `启用 ${name}`),
  trashLabel: (name: string) => `将 ${name} 移至回收站`,
  openFolder: "打开数据包文件夹",
  add: "添加数据包",
  checkUpdates: "检查更新",
  noUpdates: "暂无可更新的数据包",
  /** 开着的游戏会按内存里的状态重写 level.dat，改了也留不住。 */
  running: "游戏正在运行，退出后才能更改数据包",
  added: (name: string) => `已添加数据包 ${name}`,
  trashed: (name: string) => `已将 ${name} 移至回收站`,
  error: {
    add: "无法添加数据包",
    trash: "无法移除数据包",
    toggle: "无法更改数据包的启用状态",
    check: "无法检查数据包更新",
    update: "无法更新数据包",
  },
} as const;
