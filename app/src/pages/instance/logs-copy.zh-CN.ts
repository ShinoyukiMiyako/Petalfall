// 实例详情页文案的简体中文源表：日志与历史、崩溃诊断、排查问题 Mod。只放文字：字符串，或只做插值的函数。
// 插值一律经 domain/format 格式化；产品名取自 app-info。

import { joinMixed, SETTINGS_SECTION_LABEL } from "../../copy/common";
import { cluePointer } from "../../copy/crash";
import { formatBytes, formatElapsed, formatMemory } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";
import type { BisectTrialKind, BisectVerdict } from "../../state/crash-bisect";
import { GPU_COPY } from "../settings/copy";

// ---------------------------------------------------------------- 日志与历史

export const LOGS_COPY = {
  consoleTitle: "启动日志",
  exportHint: "导出此实例的脱敏日志、崩溃报告与 Mod 列表，不受当前筛选条件影响。分享前请检查文件内容。",
  live: (phase: string) => `实时 · ${phase}`,
  sessionEnded: "本次会话 · 已结束",
  lastLaunch: (relative: string) => `最近一次启动 · ${relative}`,
  lastLaunchCrashed: (relative: string) => `最近一次启动 · ${relative} · 以崩溃结束`,
  noRecord: "暂无启动记录",
  /** 最近一次启动的日志不在、以前各局还在时的副标题。 */
  noLatestRecord: "未找到最近一次启动的日志",
  levelFilter: "按级别筛选",
  sourceFilter: "按来源筛选",
  wrapSaveFailed: "无法保存「自动换行」",
  noLinesForFilter: "当前筛选下暂无日志行",
  emptyTitle: "暂无日志",
  emptyBody: "游戏启动后，此处将实时滚动显示输出，并在游戏结束后保留完整日志。",
  /** 同上的空状态：以前各局列在卡头右上角的下拉列表里。 */
  earlierOnlyTitle: "可查看以前的启动记录",
  earlierOnlyBody: "请在右上角的下拉列表中选择要查看的启动记录。",
  noOutputTitle: "本次游戏未记录输出",
  noOutputBody: `${APP_NAME}在本次游戏中途退出，此后的输出未在此处记录。游戏自身的日志位于 logs 文件夹中。`,
  error: "无法读取上次的日志",
  retry: "重试",
  earlierLaunch: (relative: string) => `较早的启动 · ${relative}`,
  earlierLaunchCrashed: (relative: string) => `较早的启动 · ${relative} · 以崩溃结束`,
  earlierError: "无法读取该次启动的日志",
  /** 对局选择的读屏名。 */
  sessionPicker: "选择启动记录",
  /** 一次启动在选项里的名字：多久以前 · 开始的钟点。 */
  sessionLabel: (relative: string, time: string) => `${relative} · ${time}`,
  /** 选项第二行：玩了多久 · 怎么结束的。 */
  sessionHint: (lasted: string, outcome: string) => `时长 ${lasted} · ${outcome}`,
  sessionRunning: "进行中",
  /** 落樱在那一局中途退出，结局没有写下。 */
  sessionEndUnknown: "未记录结束情况",
  sessionOutcome: {
    exited: "正常退出",
    crashed: "已崩溃",
    killed: "手动结束",
    failed: "启动失败",
    cancelled: "已取消启动",
  },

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
  copyPath: "复制日志路径",
  fullLog: "完整日志",
  clueCount: (n: number) => `找到 ${n} 条线索`,
  /** 接在线索数后面的半句。 */
  clueTail: (labels: readonly string[]) => `，${cluePointer(labels)}`,
  /** 接在「未匹配到已知原因」后面的半句。 */
  noClueTail: (explain: string) => `，${explain}`,
  stale: (relative: string) => `${joinMixed("这是", relative, "的崩溃")}，此后已正常启动过。`,
  runningAgain: "游戏正在运行。如再次崩溃，此处将显示新的诊断。",
  matchedLine: (line: number) => `命中的日志行 · 第 ${line} 行`,
  matchedLineIn: (source: string, line: number) => `命中的日志行 · ${source} 第 ${line} 行`,
  exitCodeLine: (code: number, hex: string) => `退出码 ${code}（${hex}）`,
  scannedTitle: "参与扫描的文件",
  scannedToggle: (n: number) => `参与扫描的文件 ${n} 个`,
  copyScannedPath: "复制路径",
  warningsTitle: "本次启动时的提醒",

  fixesTitle: "一键尝试",
  fixesSubtitle: "按线索推荐，改动均可随时改回",
  undo: "撤销",
  compareLog: "对照完整日志",
  compareLogNote: "线索不足时，崩溃前的警告常能找到更早的源头。",
  open: "打开",
  switchJava: (major: number) => `切换到 Java ${major}`,
  downloadJava: (major: number) => `下载 Java ${major}`,
  javaNote: (major: number) => `将此实例的 Java 固定为本机的 Java ${major}`,
  javaDownloadNote: (major: number) => `本机未安装 Java ${major}，下载后此实例固定使用它`,
  javaDone: (major: number) => `已改为 Java ${major}，下次启动生效`,
  javaValue: (major: number) => `Java ${major}`,
  javaQueued: "已加入下载队列，下载后此实例固定使用它",
  enabledDone: (name: string) => `已启用 ${name}，下次启动生效`,
  disabledToast: (names: readonly string[]) => `已停用 ${names.join("、")}`,
  enabledToast: (names: readonly string[]) => `已启用 ${names.join("、")}`,
  memoryDone: (mb: number) => `已调整为 ${formatMemory(mb)}，下次启动生效`,
  memoryInJvmArgsNote: "本次游戏的最大内存由 JVM 参数中的 -Xmx 指定，不受内存设置控制",
  memoryInGlobalArgsNote: `「设置 · ${SETTINGS_SECTION_LABEL.game}」的全局 JVM 参数中含有 -Xmx，内存设置不生效`,
  java64Done: "已改为自动选择 Java，下次启动生效",
  java64Note: "本次使用的是 32 位 Java，无法分配这么多内存",
  /** 键为被拒参数的出处。 */
  jvmArgsNote: {
    instance: "自定义 JVM 参数位于实例设置中，请更正或删除有误的一项",
    global: `有误的参数位于「设置 · ${SETTINGS_SECTION_LABEL.game}」的全局 JVM 参数中，请更正或删除`,
    both: `请检查实例设置与「设置 · ${SETTINGS_SECTION_LABEL.game}」中的 JVM 参数，更正或删除有误的一项`,
  },
  enableMod: (name: string) => `启用 ${name}`,
  enableModNote: "日志指向的前置已安装，但处于停用状态",
  installDependencyNote: "自动查找此实例缺少的前置并安装",
  installDependencyQueued: "已加入下载队列，安装完成后下次启动生效",
  searchMod: (detail: string) => `搜索 ${detail}`,
  searchProviderNote: "在发现页查找该语言支持库，安装目标预选为此实例",
  findOnDiscover: "在发现页查找",
  updateLoader: "更新加载器",
  updateLoaderNote: "日志要求的是其他版本的加载器，游戏版本保持不变",
  updateLoaderQueued: "已加入下载队列，升级完成后下次启动生效",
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
  driverNote: "无法自动修复，请按以下步骤排查",
  driverStep1: "到显卡厂商官网更新驱动",
  driverStep2: "打开 Windows 图形设置（Windows 10：设置 → 系统 → 显示 → 图形设置；Windows 11：设置 → 系统 → 屏幕 → 显示卡），将 java.exe 设为「高性能」",
  copyJava: "复制 java.exe 路径",
  switchGpu: "改用独立显卡",
  // 显卡名字很长，写进说明会多占好几行，留到完成后的通知里写
  gpuNote: "游戏可能运行在核显上",
  gpuDone: "已改用独立显卡，下次启动生效",
  gpuToast: "已改用独立显卡",
  gpuToastBody: (highPerformance: string) =>
    // 关掉开关只是以后不再写，已经写进 Windows 的那一条要另外改回，办法写在设置的显卡卡片里
    `下次启动游戏时将使用 ${highPerformance}。如需改回，请查看「设置 · ${SETTINGS_SECTION_LABEL.java}」中的「${GPU_COPY.title}」`,
  graphicsApi: "图形 API",
  graphicsApiRunning: "游戏正在运行，结束后才能更改图形 API",
  useOpengl: "改用 OpenGL",
  openglNote: "游戏可能运行在 Vulkan 上",
  openglDone: "已改用 OpenGL，下次启动生效",
  openglAlready: "图形 API 已是 OpenGL，未作更改",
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
  modsError: "无法读取 Mod 列表",
  retry: "重试",
} as const;

/** 崩溃页「排查是哪个 Mod」卡：在实例副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。 */
export const BISECT_COPY = {
  title: "排查是哪个 Mod",
  subtitle: "在副本上分批停用 Mod 试跑，原实例不受影响",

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
  trialScopeStarting: (enabled: number, suspects: number) => `启用 ${enabled} 个 Mod · 嫌疑范围 ${suspects} 个 · 正在启动游戏…`,
  trialScopeRunning: (enabled: number, suspects: number) => `启用 ${enabled} 个 Mod · 嫌疑范围 ${suspects} 个 · 游戏正在运行`,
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
  trialClues: (labels: readonly string[]) => labels.join("、"),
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
