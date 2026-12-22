// 崩溃诊断文案的简体中文源表：类别、退出码、线索的拼句，以及导出诊断包。只放文字：字符串，或只做插值的函数。

import { formatMemory } from "../domain/format";
import type { CrashSource, ExitCodeKind } from "../ipc/diagnostics";
import { APP_NAME } from "../lib/app-info";
import { joinMixed } from "./common";
import type { CrashCategoryName } from "./crash";

// ---------------------------------------------------------------- 崩溃诊断

/** 线索与扫描文件的来源名。 */
export const CRASH_SOURCE_LABEL: Readonly<Record<CrashSource, string>> = {
  session_log: "会话日志",
  crash_report: "崩溃报告",
  hs_err: "JVM 错误日志",
  exit_code: "退出码",
};

/** 退出码说明：phrase 用在页头括注与 native_crash 的解释里，explain 是摘要卡退出码行的悬停提示。 */
export const EXIT_CODE_COPY: Readonly<Record<ExitCodeKind, { phrase: string; explain: string }>> = {
  access_violation: {
    phrase: "访问冲突",
    explain: "游戏进程读写了不允许访问的内存，多见于显卡驱动、Java 本体或带本地库的 Mod。",
  },
  stack_buffer_overrun: {
    phrase: "进程紧急中止",
    explain: "进程自行触发了紧急中止，Java 遇到致命错误后常以此退出码退出。JVM 错误日志中通常有更多线索。",
  },
  generic_failure: {
    phrase: "报错退出",
    explain: "退出码 1 只表示进程报错退出，具体原因请查看日志。",
  },
};

/** 每一类的标签、线索卡标题与解释。explain 是没有具体名字时的通用句，explainNamed 是日志点出了名字（Mod、文件、参数）的写法。 */
export const CRASH_CATEGORY_TEXT = {
  manual_debug_crash: {
    label: "手动触发",
    title: "你认真的吗...?",
    explain: "此崩溃由按住 F3+C 十秒手动触发，游戏本身没有问题。",
  },
  java_version_mismatch: {
    label: "Java 版本不匹配",
    title: "Java 版本与游戏或 Mod 不匹配",
    explain: (currentJava: number, requiredJava: number) => `本次使用的是 Java ${currentJava}，日志中有内容需要 Java ${requiredJava}。`,
  },
  out_of_memory: {
    label: "内存不足",
    title: "游戏内存不足",
    explain: (maxMemoryMb: number) => `本次的最大内存为 ${formatMemory(maxMemoryMb)}，日志中出现了内存耗尽。`,
  },
  dependency_version_mismatch: {
    label: "前置版本不匹配",
    title: "前置 Mod 版本不匹配",
    explain: "日志中有前置 Mod 已安装，但版本不匹配。",
    explainNamed: (mod: string) => `日志指向 ${mod} 已安装，但版本不匹配。`,
  },
  missing_dependency: {
    label: "缺少前置",
    title: "缺少前置 Mod",
    explain: "日志中有 Mod 缺少前置，或前置版本不满足要求。",
    explainNamed: (mod: string) => `日志指向缺少 ${mod}。`,
  },
  mixin_failure: {
    label: "Mixin 注入失败",
    title: "Mod 注入失败",
    explain: "常见于两个 Mod 互相冲突，或某个 Mod 不支持当前游戏版本。",
  },
  duplicate_mod: {
    label: "重复的 Mod",
    title: "同一个 Mod 安装了多份",
    explain: (mod: string) => `日志指向 ${mod} 有多个文件。请只保留一个版本。`,
  },
  missing_language_provider: {
    label: "缺少语言支持",
    title: "Mod 需要的语言支持库未安装",
    explain: "日志指向有 Mod 缺少语言支持库。",
    explainForgeBuiltin: (provider: string) => `日志指向有 Mod 是为另一个版本的 Forge 制作的，该 Mod 需要 ${provider}。`,
    explainNamed: (provider: string) => `日志指向缺少语言支持库 ${provider}。该库本身也是一个 Mod。`,
  },
  game_version_mismatch: {
    label: "版本不符",
    title: "Mod 要求其他游戏或加载器版本",
    explain: "日志中有 Mod 不支持当前的游戏版本或加载器版本。",
    explainNamed: (mod: string) => `日志指向 ${mod} 需要另一个版本的 Minecraft 或加载器。`,
  },
  optifine_incompatible: {
    label: "OptiFine 不兼容",
    title: "OptiFine 与当前加载器不兼容",
    explain: "日志指向 OptiFine 与此实例的加载器版本不匹配。OptiFine 只支持特定版本的 Forge 与 NeoForge，在 Fabric 与 Quilt 上还需额外安装转接 Mod。",
  },
  native_library_missing: {
    label: "本地库缺失",
    title: "本地库加载失败",
    explain: "游戏所需的本地库未正确解压或加载。游戏目录路径含中文或特殊字符时也常出现此线索。",
  },
  intel_graphics_driver: {
    label: "Intel 显卡驱动",
    title: "Intel 集成显卡驱动出错",
    explain: "日志指向 Intel 集成显卡的驱动。请先更新驱动，再尝试让游戏改用独立显卡。",
    explainNamed: (file: string) => `日志指向 Intel 集成显卡的驱动文件 ${file}。请先更新驱动，再尝试让游戏改用独立显卡。`,
    cause: "日志指向 Intel 集成显卡的驱动。",
    causeNamed: (file: string) => `日志指向 Intel 集成显卡的驱动文件 ${file}。`,
  },
  graphics_driver: {
    label: "显卡驱动",
    title: "显卡驱动或图形 API 不可用",
    explain: "游戏未能创建窗口，多见于显卡驱动过旧，或游戏运行在集成显卡上。",
    explainNamed: (file: string) => `日志指向显卡的驱动文件 ${file}。请先更新驱动，再尝试让游戏改用独立显卡。`,
    explainNvidia: (file: string) => `日志指向 NVIDIA 显卡的驱动文件 ${file}。请更新显卡驱动后重试。`,
    cause: "游戏未能创建窗口，多见于显卡驱动过旧，或游戏运行在集成显卡上。",
    causeNamed: (file: string) => `日志指向显卡的驱动文件 ${file}。`,
  },
  corrupted_jar: {
    label: "文件损坏",
    title: "游戏或 Mod 文件损坏",
    explain: "有 jar 文件不完整或被改动过。",
  },
  loopback_unavailable: {
    label: "本机连接失败",
    title: "Java 无法建立本机连接",
    explain: `使用网络的 Mod 无法启动。从 AI 工具、打包版终端等打包应用中启动${APP_NAME}时，写入临时目录的文件将被系统重定向，Java 无法连接自身。请从开始菜单直接打开${APP_NAME}后重试，或将环境变量 TEMP 更改到 AppData 之外。安全软件拦截时也会出现此问题。`,
  },
  jvm_args_invalid: {
    label: "JVM 参数有误",
    title: "Java 不接受这些 JVM 参数",
    // 参数写在实例设置还是全局参数里，要对过两处的参数才知道，由一键尝试那一行说
    explain: "日志指向自定义的 JVM 参数，Java 未能启动。请更正或删除有误的参数后重试。",
    explainNamed: (arg: string) => `日志指向 JVM 参数 ${arg}。Java 无法识别该参数，未能启动。请更正或删除该参数后重试。`,
  },
  native_crash: {
    label: "进程异常退出",
    title: "游戏进程异常退出",
    /** JVM 错误头里的异常码：先是不认得的，再是认得、带短语的。 */
    explainException: (code: string) =>
      `JVM 记录了异常 ${code}，进程在原生代码中崩溃。日志中没有更具体的线索。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。`,
    explainKnownException: (code: string, phrase: string) =>
      `JVM 记录了异常 ${code}（${phrase}），进程在原生代码中崩溃。日志中没有更具体的线索。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。`,
    explainExitCode: (hex: string, phrase: string) =>
      `退出码 ${hex}（${phrase}），日志中未匹配到已知原因。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。`,
  },
} as const;

/** 游戏能换图形 API 时，显卡类线索的解释：cause 是上面表里的同名一句，后面接改用 OpenGL 的办法与设置所在的位置。 */
export const explainWithOpengl = (cause: string) =>
  `${cause}请将图形 API 改为 OpenGL 后重试，该设置位于游戏内的「选项 → 视频设置 → 图形 API」。仍然崩溃时，请更新显卡驱动。`;

/** 崩溃通用句式「日志指向 A 与 B」的各段。 */
export const CLUE_COPY = {
  /** 类别嵌进这句话时的写法：中文与标签相同，英文要换成带冠词的小写词组。 */
  inSentence: (category: CrashCategoryName): string => CRASH_CATEGORY_TEXT[category].label,
  two: (a: string, b: string) => joinMixed(a, "与", b),
  three: (a: string, b: string, c: string) => joinMixed(`${a}、${b}`, "与", c),
  /** total 是全部类别数，含写出来的两类。 */
  many: (a: string, b: string, total: number) => joinMixed(`${a}、${b}`, "等", `${total} 类问题`),
  logPointsTo: (clues: string) => joinMixed("日志指向", clues),
  exitCodePointsTo: (clues: string) => joinMixed("退出码指向", clues),
} as const;

/** 摘要卡页头小字：什么时候崩的、退出码是多少。relative 是「3 分钟前」「昨天」一类的相对时间。 */
export const EXIT_LINE = {
  unknown: (relative: string) => `${relative}崩溃 · 退出码未知`,
  plain: (relative: string, exitCode: number) => `${relative}崩溃 · 退出码 ${exitCode}`,
  known: (relative: string, exitCode: number, hex: string, phrase: string) => `${relative}崩溃 · 退出码 ${exitCode}（${hex} ${phrase}）`,
} as const;

/** 「调到 n GB」一行的说明：此实例自己的设置，或跟随全局。 */
export const MEMORY_NOTE = {
  own: (currentMb: number) => `当前最大内存 ${formatMemory(currentMb)}，只更改此实例`,
  global: (currentMb: number) => `当前最大内存 ${formatMemory(currentMb)}（跟随全局），只更改此实例`,
} as const;

export const CRASH_COPY = {
  noClueTitle: "未匹配到已知原因",
  noClueExplain: "请对照完整日志排查。崩溃前的警告中往往能找到更早的源头。",
  clueIndex: (n: number) => `线索 ${n}`,
  /** 一键尝试 · 内存。 */
  raiseMemory: (targetMb: number) => `调到 ${formatMemory(targetMb)}`,
  memoryAtCap: (totalMb: number) => `已达本机可分配的上限（物理内存共 ${formatMemory(totalMb)}）。请关闭其他程序，或减少 Mod 与高清资源包`,
  lowerMemory: (targetMb: number) => `调低到 ${formatMemory(targetMb)}`,
  lowerMemoryNote: (currentMb: number) => `本机剩余内存不足以分配 ${formatMemory(currentMb)}`,
  use64BitJava: "改用 64 位 Java",
  openInstanceSettings: "打开实例设置",
} as const;

// ---------------------------------------------------------------- 诊断包

export const DIAG_BUNDLE_COPY = {
  action: "导出诊断包",
  dialogTitle: "导出诊断包",
  filter: "诊断包（*.zip）",
  failed: "无法导出诊断包",
  /** 实例页按钮的说明气泡。 */
  instanceHint: "打包此实例的日志、崩溃报告与 Mod 列表，令牌、玩家名、用户目录与 IP 地址已隐藏。分享前请检查文件内容",
  /** 关于页那一行的说明：这里只收落樱自身。 */
  launcherHint: `打包${APP_NAME}的日志与系统信息，令牌、玩家名、用户目录与 IP 地址已隐藏。分享前请检查文件内容`,
} as const;

/** 导出完成的通知；收全了时正文写保存的路径，没收全时写 skipped。 */
export const DIAG_BUNDLE_EXPORTED = {
  title: "已导出诊断包",
  skipped: (n: number) => `有 ${n} 项未能收入，原因见包内的 summary.txt`,
} as const;
