// 崩溃诊断的文案：类别、退出码、线索的拼句，以及导出诊断包。

import { formatMemory } from "../domain/format";
import type { CrashSource, ExitCodeKind, ExitCodeNoteDto } from "../ipc/diagnostics";
import { APP_NAME } from "../lib/app-info";
import { joinMixed } from "./common";

// ---------------------------------------------------------------- 崩溃诊断

/** 与后端规则的优先级同序；native_crash 只作兜底，排在最后。 */
export const CRASH_CATEGORIES = [
  "manual_debug_crash",
  "java_version_mismatch",
  "out_of_memory",
  "jvm_args_invalid",
  "missing_language_provider",
  "game_version_mismatch",
  "dependency_version_mismatch",
  "missing_dependency",
  "optifine_incompatible",
  "mixin_failure",
  "duplicate_mod",
  "native_library_missing",
  "intel_graphics_driver",
  "graphics_driver",
  "corrupted_jar",
  "loopback_unavailable",
  "native_crash",
] as const;
export type CrashCategoryName = (typeof CRASH_CATEGORIES)[number];

export interface CrashExplainContext {
  /** 诊断条目的 detail 原文。 */
  detail: string | null;
  /** 这次所用 Java 的主版本。 */
  currentJava: number | null;
  /** 推算出的要求主版本。 */
  requiredJava: number | null;
  /** 这次的最大内存（MB）。 */
  maxMemoryMb: number | null;
  /** 这次的退出码。 */
  exitCode: number | null;
  /** 退出码在对照表里时的说明。 */
  exitNote: ExitCodeNoteDto | null;
}

interface CrashCategoryCopy {
  label: string;
  title: string;
  explain(ctx: CrashExplainContext): string;
}

function need<T>(value: T | null, what: string, category: CrashCategoryName): T {
  if (value === null) throw new Error(`诊断 ${category} 的解释需要 ${what}`);
  return value;
}

/** Forge 自带的语言支持 id：日志说缺它们时没有可装的 Mod。 */
const FORGE_BUILTIN_PROVIDERS: readonly string[] = ["javafml", "lowcodefml"];

export function isForgeBuiltinProvider(detail: string): boolean {
  return FORGE_BUILTIN_PROVIDERS.includes(detail.toLowerCase());
}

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

/** detail 是十六进制异常码的写法（来自 JVM 错误头或退出码）。 */
const NATIVE_EXCEPTION_CODE = /^0x[0-9A-F]{8}$/;
const NATIVE_EXCEPTION_KIND: Readonly<Record<string, ExitCodeKind | undefined>> = { "0xC0000005": "access_violation", "0xC0000409": "stack_buffer_overrun" };

/** 手动触发的崩溃不是故障，这句话顶替「日志指向」的句式。 */
const MANUAL_CRASH_NOTE = "此崩溃由按住 F3+C 十秒手动触发，游戏本身没有问题。";

export const CRASH_CATEGORY: Readonly<Record<CrashCategoryName, CrashCategoryCopy>> = {
  manual_debug_crash: {
    label: "手动触发",
    title: "你认真的吗...?",
    explain: () => MANUAL_CRASH_NOTE,
  },
  java_version_mismatch: {
    label: "Java 版本不匹配",
    title: "Java 版本与游戏或 Mod 不匹配",
    explain: (c) =>
      `本次使用的是 Java ${need(c.currentJava, "当前 Java 主版本", "java_version_mismatch")}，日志中有内容需要 Java ${need(c.requiredJava, "要求的 Java 主版本", "java_version_mismatch")}。`,
  },
  out_of_memory: {
    label: "内存不足",
    title: "游戏内存不足",
    explain: (c) => `本次的最大内存为 ${formatMemory(need(c.maxMemoryMb, "最大内存", "out_of_memory"))}，日志中出现了内存耗尽。`,
  },
  dependency_version_mismatch: {
    label: "前置版本不匹配",
    title: "前置 Mod 版本不匹配",
    explain: (c) => (c.detail === null ? "日志中有前置 Mod 已安装，但版本不匹配。" : `日志指向 ${c.detail} 已安装，但版本不匹配。`),
  },
  missing_dependency: {
    label: "缺少前置",
    title: "缺少前置 Mod",
    explain: (c) => (c.detail === null ? "日志中有 Mod 缺少前置，或前置版本不满足要求。" : `日志指向缺少 ${c.detail}。`),
  },
  mixin_failure: {
    label: "Mixin 注入失败",
    title: "Mod 注入失败",
    explain: () => "常见于两个 Mod 互相冲突，或某个 Mod 不支持当前游戏版本。",
  },
  duplicate_mod: {
    label: "重复的 Mod",
    title: "同一个 Mod 安装了多份",
    explain: (c) => `日志指向 ${need(c.detail, "重复的 Mod 名", "duplicate_mod")} 有多个文件。请只保留一个版本。`,
  },
  missing_language_provider: {
    label: "缺少语言支持",
    title: "Mod 需要的语言支持库未安装",
    explain: (c) => {
      if (c.detail === null) return "日志指向有 Mod 缺少语言支持库。";
      // javafml、lowcodefml 是 Forge 自带的语言支持：缺它说明 Mod 是给另一个版本的 Forge 做的，而不是少装了什么
      if (isForgeBuiltinProvider(c.detail)) return `日志指向有 Mod 是为另一个版本的 Forge 制作的，该 Mod 需要 ${c.detail}。`;
      return `日志指向缺少语言支持库 ${c.detail}。该库本身也是一个 Mod。`;
    },
  },
  game_version_mismatch: {
    label: "版本不符",
    title: "Mod 要求其他游戏或加载器版本",
    explain: (c) => (c.detail === null ? "日志中有 Mod 不支持当前的游戏版本或加载器版本。" : `日志指向 ${c.detail} 需要另一个版本的 Minecraft 或加载器。`),
  },
  optifine_incompatible: {
    label: "OptiFine 不兼容",
    title: "OptiFine 与当前加载器不兼容",
    explain: () => "日志指向 OptiFine 与此实例的加载器版本不匹配。OptiFine 只支持特定版本的 Forge，在 Fabric 与 Quilt 上还需额外安装转接 Mod。",
  },
  native_library_missing: {
    label: "本地库缺失",
    title: "本地库加载失败",
    explain: () => "游戏所需的本地库未正确解压或加载。游戏目录路径含中文或特殊字符时也常出现此线索。",
  },
  intel_graphics_driver: {
    label: "Intel 显卡驱动",
    title: "Intel 集成显卡驱动出错",
    explain: (c) =>
      c.detail === null
        ? "日志指向 Intel 集成显卡的驱动。请先更新驱动，再尝试让游戏改用独立显卡。"
        : `日志指向 Intel 集成显卡的驱动文件 ${c.detail}。请先更新驱动，再尝试让游戏改用独立显卡。`,
  },
  graphics_driver: {
    label: "显卡驱动",
    title: "显卡驱动或 OpenGL 不可用",
    explain: () => "游戏未能创建窗口，多见于显卡驱动过旧，或游戏运行在集成显卡上。",
  },
  corrupted_jar: {
    label: "文件损坏",
    title: "游戏或 Mod 文件损坏",
    explain: () => "有 jar 文件不完整或被改动过。",
  },
  loopback_unavailable: {
    label: "本机连接失败",
    title: "Java 无法建立本机连接",
    explain: () =>
      `使用网络的 Mod 无法启动。从 AI 工具、打包版终端等打包应用中启动${APP_NAME}时，写入临时目录的文件将被系统重定向，Java 无法连接自身。请从开始菜单直接打开${APP_NAME}后重试，或将环境变量 TEMP 更改到 AppData 之外。安全软件拦截时也会出现此问题。`,
  },
  jvm_args_invalid: {
    label: "JVM 参数有误",
    title: "Java 不接受这些 JVM 参数",
    explain: (c) =>
      c.detail === null
        ? "日志指向自定义的 JVM 参数，Java 未能启动。请在实例设置中更正或删除有误的参数后重试。"
        : `日志指向 JVM 参数 ${c.detail}。Java 无法识别该参数，未能启动。请在实例设置中更正或删除该参数后重试。`,
  },
  native_crash: {
    label: "进程异常退出",
    title: "游戏进程异常退出",
    explain: (c) => {
      // JVM 自己接住原生异常时以退出码 1 结束，真正的异常码只在错误头里，这时不能拿 1 来解释
      if (c.detail !== null && NATIVE_EXCEPTION_CODE.test(c.detail) && (c.exitNote === null || c.exitNote.hex !== c.detail)) {
        const kind = NATIVE_EXCEPTION_KIND[c.detail];
        const phrase = kind === undefined ? "" : `（${EXIT_CODE_COPY[kind].phrase}）`;
        return `JVM 记录了异常 ${c.detail}${phrase}，进程在原生代码中崩溃。日志中没有更具体的线索。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。`;
      }
      const code = need(c.exitCode, "退出码", "native_crash");
      const note = need(c.exitNote, "退出码说明", "native_crash");
      if (note.code !== code) throw new Error(`退出码说明 ${note.code} 与退出码 ${code} 对不上`);
      return `退出码 ${note.hex}（${EXIT_CODE_COPY[note.kind].phrase}），日志中未匹配到已知原因。此问题常见于显卡驱动、Java 本体或带本地库的 Mod。可先更新显卡驱动，再更换 Java 版本重试。`;
    },
  },
};

export function isCrashCategory(value: string): value is CrashCategoryName {
  return (CRASH_CATEGORIES as readonly string[]).includes(value);
}

/**
 * 诊断类别的标签。前后端随同一个安装包发布，出现未知类别说明发布有缺陷：直接抛错交给页面错误边界，不静默回落。
 */
export function crashCategoryLabel(category: string): string {
  if (!isCrashCategory(category)) throw new Error(`未知的崩溃诊断类别：${category}`);
  return CRASH_CATEGORY[category].label;
}

/** 类别列表拼接：A；A与B；A、B与C；A、B等 n 类问题。 */
export function joinCrashLabels(labels: readonly string[]): string {
  if (labels.length === 0) throw new Error("类别列表为空时不应拼接");
  if (labels.length === 1) return labels[0];
  if (labels.length === 2) return joinMixed(labels[0], "与", labels[1]);
  if (labels.length === 3) return joinMixed(`${labels[0]}、${labels[1]}`, "与", labels[2]);
  return joinMixed(`${labels[0]}、${labels[1]}`, "等", `${labels.length} 类问题`);
}

/**
 * 崩溃通用句式的主干：「日志指向 A 与 B」。native_crash 是退出码兜底，不来自任何一行日志，
 * 线索只有它时写「退出码指向」，否则紧接着的解释「日志中未匹配到已知原因」就和这句对不上。
 */
export function cluePointer(labels: readonly string[]): string {
  const onlyExitCode = labels.every((label) => label === CRASH_CATEGORY.native_crash.label);
  return joinMixed(onlyExitCode ? "退出码指向" : "日志指向", joinCrashLabels(labels));
}

export const CRASH_COPY = {
  manualNote: MANUAL_CRASH_NOTE,
  noClueTitle: "未匹配到已知原因",
  noClueExplain: "请对照完整日志排查。崩溃前的警告中往往能找到更早的源头。",
  exitLine: (relative: string, exitCode: number | null, note: ExitCodeNoteDto | null) => {
    if (exitCode === null) return `${relative}崩溃 · 退出码未知`;
    if (note === null) return `${relative}崩溃 · 退出码 ${exitCode}`;
    if (note.code !== exitCode) throw new Error(`退出码说明 ${note.code} 与退出码 ${exitCode} 对不上`);
    return `${relative}崩溃 · 退出码 ${exitCode}（${note.hex} ${EXIT_CODE_COPY[note.kind].phrase}）`;
  },
  clueIndex: (n: number) => `线索 ${n}`,
  /** 一键尝试 · 内存。 */
  raiseMemory: (targetMb: number) => `调到 ${formatMemory(targetMb)}`,
  memoryNote: (currentMb: number, followsGlobal: boolean) =>
    followsGlobal ? `当前最大内存 ${formatMemory(currentMb)}（跟随全局），只更改此实例` : `当前最大内存 ${formatMemory(currentMb)}，只更改此实例`,
  memoryAtCap: (totalMb: number) => `已达本机可分配的上限（物理内存共 ${formatMemory(totalMb)}）。请关闭其他程序，或减少 Mod 与高清资源包`,
  lowerMemory: (targetMb: number) => `调低到 ${formatMemory(targetMb)}`,
  lowerMemoryNote: (currentMb: number) => `本机剩余内存不足以分配 ${formatMemory(currentMb)}`,
  use64BitJava: "改用 64 位 Java",
  openInstanceSettings: "打开实例设置",
} as const;

// ---------------------------------------------------------------- 诊断包

/** 导出诊断包：实例的崩溃诊断页与「设置 · 关于」共用。 */
export const DIAG_BUNDLE_COPY = {
  action: "导出诊断包",
  dialogTitle: "导出诊断包",
  filter: "诊断包（*.zip）",
  failed: "无法导出诊断包",
  /** 实例页按钮的说明气泡。 */
  instanceHint: "打包此实例的日志、崩溃报告与 Mod 列表，令牌、玩家名、用户目录与 IP 地址已隐藏。分享前请检查文件内容",
  /** 关于页那一行的说明：这里只收落樱自身。 */
  launcherHint: `打包${APP_NAME}的日志与系统信息，令牌、玩家名、用户目录与 IP 地址已隐藏。分享前请检查文件内容`,
  exported: (path: string, skipped: number) =>
    skipped === 0 ? { title: "已导出诊断包", body: path } : { title: "已导出诊断包", body: `有 ${skipped} 项未能收入，原因见包内的 summary.txt` },
} as const;
