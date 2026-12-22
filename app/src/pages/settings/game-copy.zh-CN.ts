// 设置页文案的简体中文源表：Java 与显卡、游戏、依赖版本与插件。只放文字，挑句子的逻辑在 game-copy.ts。产品名一律经 APP_NAME 拼入。

import { formatBytes } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";

// ---------------------------------------------------------------- Java

/** 实例要求的主版本列在「主版本」之后；还没有实例时不列。 */
const majorsAfter = (majors: readonly number[]) => (majors.length === 0 ? "" : `：${majors.map((m) => `Java ${m}`).join(" / ")}`);

export const JAVA_COPY = {
  title: "Java 运行时",
  subtitle: "适用于设为「自动选择」的实例，单个实例仍可单独指定",
  rescan: "重新扫描",
  autoDownload: "自动下载 Java",
  autoDownloadDesc: "启动时缺少匹配的运行时，自动下载对应版本。托管的 Java 有新版本时，在游戏未运行时自动更新",
  defaultJava: "默认 Java",
  auto: "自动选择",
  recommended: "推荐",
  /** 「自动选择」的说明，按自动下载的开关取：开着时缺的自动下载，关着时只提示安装。 */
  autoDesc: {
    download: (majors: readonly number[]) => `按每个实例的游戏版本选择匹配的主版本${majorsAfter(majors)}，缺少时自动下载。`,
    prompt: (majors: readonly number[]) => `按每个实例的游戏版本选择匹配的主版本${majorsAfter(majors)}，缺少时提示安装。`,
  },
  runtime: (major: number) => `Java ${major}`,
  bits64: "64 位",
  bits32: "32 位",
  users: (n: number, major: number) => `${n} 个实例需要 Java ${major}`,
  noUsers: "暂无实例需要此版本",
  pinnedNote: "固定为单一 Java 后，需要其他主版本的实例（例如 1.12.2 需要 Java 8、1.21 需要 Java 21）将启动失败，除非在实例设置中单独指定。",
  pinnedMissing: "未找到默认 Java，跟随全局的实例将启动失败",
  useAuto: "改回自动选择",
  pickAgain: "重新选择",
  /** 缺少的主版本列成一串，填进下面三句的 list。 */
  majorList: (majors: readonly number[]) => majors.map((m) => `Java ${m}`).join("、"),
  missingAuto: (list: string) => `缺少 ${list}，首次启动对应实例时将自动下载。`,
  missingManual: (list: string) => `缺少 ${list}，对应实例将启动失败。请在下方手动下载，或开启「自动下载 Java」。`,
  missingPinned: (list: string) => `缺少 ${list}。默认 Java 固定后不会自动下载。请在下方手动下载，再到实例设置中单独指定。`,
  bits32Note: "32 位 Java 最多只能使用约 1.5 GB 内存，已安装 Mod 的实例很容易内存不足。",
  scanDone: (n: number) => `扫描完成，找到 ${n} 个 Java 运行时`,
  scanDiff: (added: number, removed: number) => `新增 ${added} 个，消失 ${removed} 个`,
  scanFailed: "扫描 Java 时出错",
  emptyTitle: "未在本机找到 Java",
  emptyAuto: "首次启动时将自动下载",
  emptyManual: "请在下方手动下载",
  downloadTitle: "下载运行时",
  downloadMajor: "要下载的主版本",
  download: "下载",
  scanPending: "正在扫描本机的 Java，扫描完成后才能得知缺少的版本",
  managedInstalled: (major: number) => `已安装托管的 Java ${major}`,
  majorUsers: (n: number) => `${n} 个实例需要`,
  noMajors: "暂无实例用到需要下载的 Java。新建实例后，此处将列出这些实例所需的主版本。",
  enqueued: (major: number) => `已加入下载队列：Java ${major}`,
  updatesTitle: "可更新的托管 Java",
  updatesDesc: "新版本下载完成并验证可运行后，才替换当前版本",
  versionChange: (from: string, to: string) => `${from} → ${to}`,
  update: "更新",
  updateEnqueued: (major: number) => `已加入下载队列：更新 Java ${major}`,
  updatesFailed: "无法检查 Java 更新",
  add: "添加 Java",
  added: (major: number) => `已添加 Java ${major}`,
  addedBody: (vendor: string, version: string) => `${vendor} ${version}`,
  addFailed: "无法添加 Java",
  pickFailed: "无法打开文件选择框",
  incomplete: "不完整",
  missingFiles: (files: readonly string[]) => `缺少 ${files.join("、")}，自动选择将跳过此运行时`,
  manualTitle: "手动添加的 Java",
  manualDesc: "移除只删除记录，不影响磁盘上的文件",
  manualDetail: (major: number, vendor: string, version: string) => `Java ${major} · ${vendor} ${version}`,
  unrecognized: "无法识别",
  unrecognizedDesc: "此位置当前无法识别 Java，文件可能已被移动",
  remove: "移除",
  removed: "已移除手动添加的 Java",
  defaultReset: "默认 Java 已改回自动选择",
  removeFailed: "无法移除 Java",
} as const;

export const GPU_COPY = {
  title: "显卡",
  subtitle: `${APP_NAME}启动的游戏所使用的显卡`,
  toggle: "游戏使用独立显卡",
  descSwitchable: (name: string) => `启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」，游戏将使用 ${name}`,
  descSingle: "本机只找到一块显卡，开启后也不会更换显卡",
  descLoading: "正在读取显卡信息…",
  descGeneric: "启动前将本次使用的 Java 设为 Windows 图形设置中的「高性能」",
  dualNote: (powerSaving: string, highPerformance: string) =>
    `本机有两块显卡：${powerSaving} 与 ${highPerformance}。笔记本电脑常默认使用省电的显卡运行游戏，帧数明显偏低。`,
  revertNote:
    "关闭后，已写入 Windows 的设置不会自动改回。如需改回，请在 Windows 设置 → 系统 → 屏幕 → 显示卡（Windows 10：系统 → 显示 → 图形设置）中将 java.exe 设为「让 Windows 决定」。",
  readFailed: "无法读取显卡信息",
} as const;

// ---------------------------------------------------------------- 游戏

export const MEMORY_COPY = {
  title: "内存",
  subtitle: (total: string) => `本机共 ${total}，此处为所有实例的默认值`,
  auto: "自动分配",
  autoDesc: (current: string) => `按每个实例的 Mod 数量与整合包推荐值估算。${current}`,
  currentInstance: (name: string, summary: string) => `当前实例「${name}」：${summary}`,
  noInstance: (recommended: string) => `暂无当前实例，按原版估算，建议 ${recommended}`,
  max: "最大内存",
  available: (mb: string) => `当前空闲 ${mb}`,
  custom: (n: number) => `${n} 个实例使用自定义内存，不受此设置影响`,
  overAvailable: (value: string, available: string) => `分配给游戏的 ${value} 已超过当前空闲内存 ${available}。浏览器、语音软件等开启过多时容易卡顿。`,
  readFailed: "无法读取本机内存信息",
} as const;

export const ISOLATION_COPY = {
  title: "版本隔离",
  setting: "隔离档位",
  note: "已有实例的存档不会移动。",
  recommended: "推荐",
  /** 改档位会让跟随全局的实例换到自己的文件夹（共用的 saves 里有存档时），或换回共用的 .minecraft 时先确认。 */
  confirmTitle: "更改隔离档位？",
  confirmIsolated: (count: number, saves: string) =>
    count === 1
      ? `1 个实例将改用自己的文件夹，${saves} 中的存档在该实例中将不再显示。原有存档不会移动，需要时可在该实例的存档卡中导入。`
      : `${count} 个实例将改用各自的文件夹，${saves} 中的存档在这些实例中将不再显示。原有存档不会移动，需要时可在这些实例的存档卡中导入。`,
  confirmShared: (count: number) =>
    count === 1 ? "1 个实例将改用共用的 .minecraft，该实例文件夹中的 config 与游戏设置将不再生效。" : `${count} 个实例将改用共用的 .minecraft，这些实例文件夹中的 config 与游戏设置将不再生效。`,
  /** 两种实例都有时两段接着写。 */
  confirmBody: (sentences: readonly string[]) => sentences.join(""),
  confirmLabel: "更改档位",
} as const;

export const ISOLATION_LEVEL = {
  disabled: { label: "关闭隔离", desc: "所有实例共用同一目录，Mod 与配置可能互相干扰（mods 或 saves 中有内容的实例仍单独存放）" },
  mod_loaders_only: { label: "仅加载器版本", desc: "已安装加载器的实例各自独立，原版共用一份" },
  non_release_only: { label: "仅非正式版本", desc: "快照与远古版本各自独立，正式版共用一份" },
  mod_loaders_and_non_release: { label: "加载器与非正式版本", desc: "已安装加载器的实例与快照各自独立存放存档、配置与资源包，纯原版正式版共用一份" },
  all: { label: "全部隔离", desc: "每个实例使用独立的 .minecraft，互不影响，占用空间最多" },
} as const;

/** 新实例默认设置的沿用开关，以及在全局设置中直接查看、从实例提取保存与清除。 */
export const NEW_INSTANCE_TEXT = {
  title: "新实例",
  template: "沿用默认设置",
  templateDesc:
    "新建实例与导入整合包时，自动补充已保存的默认设置（options.txt 键位与视距、servers.dat 服务器列表，以及 OptiFine 设置文件），实例中已有的文件保持不变。关闭后一律不沿用，已保存的默认设置仍保留。",
  manageTitle: "当前默认设置",
  sourceSaved: (relative: string) => ({ before: "取自「", after: `」，${relative}保存` }),
  sourceUnsaved: { before: "取自「", after: "」" },
  unknownSource: "已保存默认设置文件（来自数据目录）",
  files: (names: readonly string[]) => `包含文件：${names.join("、")}`,
  absent: "暂无默认设置",
  noInstancesHint: "当前游戏目录中暂无实例，新建或导入并启动一次游戏后即可提取。",
  noReadyInstancesHint: "现有实例正在安装，完成后即可提取。",
  readFailed: "无法读取默认设置",
  sourceTitle: "来源实例",
  sourceDesc: "从所选实例提取游戏设置，保存为默认设置或应用到其他实例。",
  noInstancesPlaceholder: "暂无可用实例",
  noInstancesReason: "当前游戏目录中暂无实例",
  noReadyInstancesReason: "现有实例正在安装，完成后才能提取",
  save: "保存为默认",
  clear: "清除",
  busy: {
    installing: "安装任务正在写入该实例的文件夹，完成后才能保存",
    renaming: "正在重命名该实例，完成后才能保存",
    deleting: "正在删除该实例",
    moving: "该实例正在移动到其他游戏目录，完成后才能保存",
    cloning: "正在复制该实例，完成后才能保存",
  },
} as const;

export const GAME_DIR_COPY = {
  title: "游戏目录",
  subtitle: "版本、库文件与共用资源存放在此目录，实例的存档按隔离策略分开",
  copyPath: "复制路径",
  openFolder: "打开文件夹",
  change: "更改",
  othersTitle: "其他文件夹",
  othersDesc: "可并存多个 .minecraft，切换后实例库将显示该目录中的实例。移除只删除记录，不改动磁盘文件",
  rediscover: "重新探测",
  unavailable: "不可达",
  unavailableTip: "当前无法访问此位置，记录仍保留",
  switch: "切换",
  remove: "移除",
  discoveredTitle: "发现未记录的文件夹",
  add: "添加",
  dataDir: "数据目录",
  addFailed: "无法添加文件夹",
  removeFailed: "无法移除文件夹",
  pickFailed: "无法打开文件夹选择框",
  dirsFailed: "无法读取游戏目录列表",
  discoverFailed: "无法探测其他启动器的文件夹",
} as const;

export const WORLD_BACKUP_COPY = {
  title: "存档备份",
  subtitle: "游戏退出后自动备份游玩过的存档。备份存放在游戏目录下，删除实例时仍保留",
  auto: "自动备份",
  autoDesc: "游戏退出后，将本次游玩的存档各备份一份",
  keep: "每个存档保留",
  keepDesc: "只清理自动备份，手动备份始终保留",
  keepOption: (n: number) => `${n} 份`,
  total: "总量上限",
  totalDesc: "超过后先删除最旧的自动备份",
  totalOption: (gb: number) => `${gb} GB`,
  /** 自动备份关着时后两项不起作用：清理只在自动备份开着时进行，每写完一份备份（手动备份也算）清理一次。 */
  pruneOff: "自动备份关闭时不会清理",
} as const;

// ---------------------------------------------------------------- 依赖版本

export const HIDDEN_VERSIONS_TEXT = {
  title: "依赖版本",
  subtitle: "实例库中不显示的原版与加载器版本，多由整合包导入时安装",
  summary: (count: number, bytes: number) => `共 ${count} 个，占用 ${formatBytes(bytes)}`,
  /** 其中有可清理的：后两个参数是无实例使用的个数与占用。 */
  summaryWithUnused: (count: number, bytes: number, unused: number, unusedBytes: number) =>
    `共 ${count} 个，占用 ${formatBytes(bytes)}，其中 ${unused} 个无实例使用，共 ${formatBytes(unusedBytes)}`,
  sizeNote: "大小只计版本文件夹，不含共用的库文件与资源文件",
  clean: "清理",
  nothingToClean: "暂无可清理的版本",
  emptyTitle: "暂无依赖版本",
  emptyBody: "导入整合包后，安装的原版与加载器版本将列在此处",
  broken: "文件不完整",
  busy: "正在使用",
  unused: "无实例使用",
  usedByOne: (name: string) => `「${name}」使用中`,
  usedByTwo: (first: string, second: string) => `「${first}」「${second}」使用中`,
  /** total 是使用它的实例总数，含写出名字的两个。 */
  usedByMany: (first: string, second: string, total: number) => `「${first}」「${second}」等 ${total} 个实例使用中`,
  inheritedOnly: "其他版本继承了此版本",
  readFailed: "无法读取依赖版本",
  confirmTitle: "清理依赖版本？",
  confirmLead: (count: number, bytes: number) => `以下 ${count} 个版本文件夹将移至回收站，共 ${formatBytes(bytes)}：`,
  confirmTail: "需要时可从回收站还原。导入使用这些版本的整合包时，将重新下载。",
  confirmLabel: (count: number) => `清理 ${count} 个版本`,
  cleanFailed: (id: string) => `无法清理「${id}」`,
  cleaned: (count: number) => `已清理 ${count} 个依赖版本`,
  cleanedBody: (bytes: number) => `${formatBytes(bytes)} 已移至回收站`,
} as const;

// ---------------------------------------------------------------- 磁盘占用

export const DISK_USAGE_TEXT = {
  title: "磁盘占用",
  subtitle: `当前游戏目录与${APP_NAME}自身文件占用的空间`,
  recalc: "重新计算",
  readFailed: "无法统计磁盘占用",
  total: (bytes: number) => `共 ${formatBytes(bytes)}`,
  gameDirTitle: "游戏目录",
  instances: (count: number) => `实例（${count} 个）`,
  baseVersions: "依赖版本",
  libraries: "库文件",
  assets: "资源文件",
  other: "其他文件",
  otherNote: "未开启版本隔离的实例共用的存档与 Mod，以及日志、截图等，计入其他文件",
  instancesTitle: "实例",
  /** 实例多时只列占用最大的几个，其余收起。 */
  instancesShowAll: (count: number) => `显示全部 ${count} 个`,
  instancesShowLess: "收起",
  launcherTitle: `${APP_NAME}的文件`,
  java: "Java",
  worldBackups: "存档备份",
  cache: "缓存",
  cleanCache: `清理${APP_NAME}缓存`,
  cacheDesc: "清理后，需要的文件将在下次使用时重新下载。",
  cacheEmpty: "暂无可清理的缓存",
  cacheTitle: `清理${APP_NAME}缓存？`,
  cacheConfirm: "清理缓存",
  cacheDone: `已清理${APP_NAME}缓存`,
  cacheSkipped: (count: number) => `${count} 处缓存未清理`,
  cacheSkippedLine: {
    linked: (path: string) => `${path}：是目录联接或符号链接`,
    protected: (path: string) => `${path}：与实例、存档等文件夹重叠`,
  },
  cacheFailed: `无法清理${APP_NAME}缓存`,
  cacheBody: (bytes: number) => `将直接删除约 ${formatBytes(bytes)} 的缓存文件，不移至回收站。之后使用时将按需重新下载。`,
  unusedTitle: "不再使用的文件",
  unusedDesc: "没有任何版本使用的库文件与资源文件，包括其他启动器安装的版本",
  unusedSome: (files: number, bytes: number) => `${files} 个文件，共 ${formatBytes(bytes)}`,
  unusedNone: "暂无不再使用的文件",
  clean: "清理",
  nothingToClean: "暂无可清理的文件",
  unresolvedReason: "部分版本无法判断使用哪些文件，暂不能清理",
  busyReason: "有游戏正在运行，或有实例正在安装、移动或复制，结束后才能清理",
  unresolvedTitle: "无法判断哪些文件不再使用",
  /** 前几个版本逐行列出，之后的只计数。 */
  unresolvedVersionJson: (id: string) => `「${id}」：版本 JSON 无法读取`,
  unresolvedMissingParent: (id: string) => `「${id}」：继承的版本缺失`,
  unresolvedFiles: (id: string) => `「${id}」：继承的版本无法读取或资源索引已损坏`,
  /**
   * 接在上面一句后面，按这个版本是哪一种指出在哪里处理。依赖版本多半是父版本已被删除，「依赖版本」卡清理得了的在那里清理即可
   * 解开；清理不了的（其他启动器安装的加载器版本，或有实例继承着）要先处理继承它的实例；以目录联接放进来的版本实例库与
   * 「依赖版本」卡都不列，只能到文件夹里处理。
   */
  unresolvedWhere: {
    instance: (line: string) => `${line}，请在实例库中修复或删除此实例`,
    base_version: (line: string) => `${line}，请先在「依赖版本」中清理此版本`,
    base_version_in_use: (line: string) => `${line}，请在实例库中修复或删除继承它的实例`,
    linked: (line: string) => `${line}。此版本是 versions 文件夹中的目录联接，实例库中不显示，请在该文件夹中修复或移除`,
  },
  unresolvedMore: (count: number) => `另有 ${count} 个版本`,
  unresolvedTail: "请修复或删除这些版本后重新计算。",
  confirmTitle: "清理不再使用的文件？",
  /** 别的游戏目录把自己的库文件或资源文件联接到这里时，那边的版本用到哪些文件查不出，只能在这里写明。 */
  confirmBody: (files: number, bytes: number) => `将删除 ${files} 个库文件与资源文件，共 ${formatBytes(bytes)}。这些文件不移至回收站，之后安装或启动用到时将重新下载。如有其他游戏目录以目录联接共用此处的库文件与资源文件，该目录中的版本用到的文件同样将被删除。`,
  confirmLabel: (files: number) => `清理 ${files} 个文件`,
  cleanFailed: "无法清理不再使用的文件",
  cleaned: (files: number) => `已清理 ${files} 个文件`,
  cleanedBody: (bytes: number) => `已释放 ${formatBytes(bytes)}`,
  cleanedWithFailures: (bytes: number, failed: number) => `已释放 ${formatBytes(bytes)}。${failed} 个文件无法删除，已跳过`,
  notCleaned: "未清理任何文件",
  notCleanedBody: "部分版本无法判断使用哪些文件",
} as const;

// ---------------------------------------------------------------- 插件

export const PLUGINS_COPY = {
  systemTitle: "插件系统",
  enable: "启用插件",
  enableDesc: `开启后可安装并运行第三方插件。关闭时${APP_NAME}不运行任何插件，也不为插件联网`,
  developerMode: "开发者模式",
  developerModeDesc: "开发者模式下可安装未经签名与审核的插件，仅用于开发。",
  developerModeNeedsSystem: "请先启用插件",
  installedTitle: "已安装的插件",
  emptyTitle: "暂无已安装的插件",
  readFailed: "无法读取插件列表",
  version: (version: string) => `版本 ${version}`,
} as const;

export const LAUNCH_DEFAULTS_COPY = {
  share: "应用到其他实例…",
  restore: "恢复上次覆盖前的设置…",
  window: "默认窗口与全屏",
  priority: "实例单独设置了窗口大小或全屏时，以实例设置为准。",
  fullscreen: "全屏启动",
  size: "默认窗口尺寸",
  unspecified: "不指定（游戏默认 1280 × 720）",
  custom: "自定义",
  width: "窗口宽度",
  height: "窗口高度",
  invalidSize: "尺寸须为整数：宽 320 到 7680、高 240 到 4320",
  saveSize: "保存尺寸",
  launch: "全局默认启动参数",
  jvm: "全局追加 JVM 参数",
  argsDesc: "在实例的 JVM 参数之前加入。请用空格或换行分隔参数，含空格的参数用双引号括起。",
  heapOverride: "此处的 -Xmx 将覆盖上方与全部实例的内存设置",
  invalidArgs: "请检查双引号是否成对，单个参数不能包含换行或空字符",
  saveArgs: "保存参数",
  reset: "重置",
  env: "全局环境变量",
  envDesc: "实例设置了同名变量时，以实例的值为准。",
  name: "变量名",
  value: "变量值",
  invalidName: "请输入不含等号的变量名",
  reserved: `此变量名由${APP_NAME}保留`,
  duplicate: "已有同名环境变量",
  add: "添加变量",
  remove: "删除变量",
} as const;

export const GLOBAL_BACKUPS_COPY = {
  deleted: "实例已删除",
  title: "全部存档备份",
  desc: "包括共用存档和已删除实例留下的备份。",
  openFolder: "打开备份文件夹",
  manage: "管理全部备份…",
  empty: "当前游戏目录中暂无存档备份",
  export: "导出压缩包…",
  exported: "已导出备份",
  target: "恢复到实例",
  /** 没有明确选实例时的选项：每个存档恢复到它自己的来源实例。 */
  targetSource: "来源实例",
  restore: "恢复…",
  /** 按来源恢复、但备份来自共用存档或来源实例已不可用时，恢复按钮的禁用原因。 */
  noSource: "没有可用的来源实例，请先在上方选择实例",
  noTarget: "暂无可用实例，请先新建实例或等待安装完成。仍可导出压缩包。",
  remove: "移至回收站",
  removeTitle: "将这份备份移至回收站？",
  removeBody: (world: string, time: string) => `将移除「${world}」在 ${time} 的备份。现有存档不受影响。`,
} as const;
