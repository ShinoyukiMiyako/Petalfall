// 崩溃诊断的文案：类别、退出码、线索的拼句，以及导出诊断包。按界面语言选表；按类别、退出码与诊断内容挑句子的逻辑只写这一份。

import type { ExitCodeKind, ExitCodeNoteDto } from "../ipc/diagnostics";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./crash.en-US";
import * as zhCN from "./crash.zh-CN";
import * as zhTW from "./crash.zh-TW";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { CRASH_SOURCE_LABEL, EXIT_CODE_COPY } = COPY;
const { CRASH_CATEGORY_TEXT: TEXT, explainWithOpengl, CLUE_COPY, EXIT_LINE, MEMORY_NOTE, DIAG_BUNDLE_EXPORTED } = COPY;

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
  /** 这个游戏版本能选图形 API，可以改用 OpenGL。 */
  graphicsApi: boolean;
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

/** detail 是十六进制异常码的写法（来自 JVM 错误头或退出码）。 */
const NATIVE_EXCEPTION_CODE = /^0x[0-9A-F]{8}$/;
const NATIVE_EXCEPTION_KIND: Readonly<Record<string, ExitCodeKind | undefined>> = { "0xC0000005": "access_violation", "0xC0000409": "stack_buffer_overrun" };

function nativeCrashExplain(c: CrashExplainContext): string {
  // JVM 自己接住原生异常时以退出码 1 结束，真正的异常码只在错误头里，这时不能拿 1 来解释
  if (c.detail !== null && NATIVE_EXCEPTION_CODE.test(c.detail) && (c.exitNote === null || c.exitNote.hex !== c.detail)) {
    const kind = NATIVE_EXCEPTION_KIND[c.detail];
    return kind === undefined ? TEXT.native_crash.explainException(c.detail) : TEXT.native_crash.explainKnownException(c.detail, EXIT_CODE_COPY[kind].phrase);
  }
  const code = need(c.exitCode, "退出码", "native_crash");
  const note = need(c.exitNote, "退出码说明", "native_crash");
  if (note.code !== code) throw new Error(`退出码说明 ${note.code} 与退出码 ${code} 对不上`);
  return TEXT.native_crash.explainExitCode(note.hex, EXIT_CODE_COPY[note.kind].phrase);
}

function categoryCopy(text: { readonly label: string; readonly title: string }, explain: CrashCategoryCopy["explain"]): CrashCategoryCopy {
  return { label: text.label, title: text.title, explain };
}

/** 日志点出了名字（Mod、文件、参数）就插进句子，没点出来用通用句。 */
function categoryWithDetail(text: { readonly label: string; readonly title: string; readonly explain: string; explainNamed(detail: string): string }): CrashCategoryCopy {
  return categoryCopy(text, (c) => (c.detail === null ? text.explain : text.explainNamed(c.detail)));
}

/** 只实现 OpenGL 的驱动文件：崩在里面说明游戏已经在用 OpenGL。NVIDIA 的 nvoglv 同时实现 Vulkan，不算。 */
const OPENGL_ONLY_DRIVER = /^(?:ig[0-9a-z]*icd(?:32|64)|atio6axx|atioglxx)\.dll$/i;
/** NVIDIA 的驱动文件：崩在里面说明游戏已经在用独立显卡。 */
const NVIDIA_DRIVER = /^nvoglv(?:32|64)\.dll$/i;

/** 线索里的驱动文件（没点出文件时为 null）说明游戏已经在用 OpenGL，再建议改成它没有用处。 */
export function isOpenglOnlyDriver(detail: string | null): boolean {
  return detail !== null && OPENGL_ONLY_DRIVER.test(detail);
}

/** 线索里的驱动文件说明游戏已经在用 NVIDIA 显卡，再建议改用独立显卡没有用处。 */
export function isNvidiaDriver(detail: string | null): boolean {
  return detail !== null && NVIDIA_DRIVER.test(detail);
}

/** 显卡类线索：能选图形 API 的版本默认可能用 Vulkan，先换成 OpenGL 比更新驱动、换显卡见效快。 */
function graphicsCategory(text: typeof TEXT.intel_graphics_driver | typeof TEXT.graphics_driver): CrashCategoryCopy {
  const plain = categoryWithDetail(text);
  return categoryCopy(text, (c) => {
    if (c.graphicsApi && !isOpenglOnlyDriver(c.detail)) return explainWithOpengl(c.detail === null ? text.cause : text.causeNamed(c.detail));
    if (c.detail !== null && isNvidiaDriver(c.detail)) return TEXT.graphics_driver.explainNvidia(c.detail);
    return plain.explain(c);
  });
}

export const CRASH_CATEGORY: Readonly<Record<CrashCategoryName, CrashCategoryCopy>> = {
  manual_debug_crash: categoryCopy(TEXT.manual_debug_crash, () => TEXT.manual_debug_crash.explain),
  java_version_mismatch: categoryCopy(TEXT.java_version_mismatch, (c) =>
    TEXT.java_version_mismatch.explain(need(c.currentJava, "当前 Java 主版本", "java_version_mismatch"), need(c.requiredJava, "要求的 Java 主版本", "java_version_mismatch")),
  ),
  out_of_memory: categoryCopy(TEXT.out_of_memory, (c) => TEXT.out_of_memory.explain(need(c.maxMemoryMb, "最大内存", "out_of_memory"))),
  dependency_version_mismatch: categoryWithDetail(TEXT.dependency_version_mismatch),
  missing_dependency: categoryWithDetail(TEXT.missing_dependency),
  mixin_failure: categoryCopy(TEXT.mixin_failure, () => TEXT.mixin_failure.explain),
  duplicate_mod: categoryCopy(TEXT.duplicate_mod, (c) => TEXT.duplicate_mod.explain(need(c.detail, "重复的 Mod 名", "duplicate_mod"))),
  missing_language_provider: categoryCopy(TEXT.missing_language_provider, (c) => {
    if (c.detail === null) return TEXT.missing_language_provider.explain;
    // javafml、lowcodefml 是 Forge 自带的语言支持：缺它说明 Mod 是给另一个版本的 Forge 做的，而不是少装了什么
    if (isForgeBuiltinProvider(c.detail)) return TEXT.missing_language_provider.explainForgeBuiltin(c.detail);
    return TEXT.missing_language_provider.explainNamed(c.detail);
  }),
  game_version_mismatch: categoryWithDetail(TEXT.game_version_mismatch),
  optifine_incompatible: categoryCopy(TEXT.optifine_incompatible, () => TEXT.optifine_incompatible.explain),
  native_library_missing: categoryCopy(TEXT.native_library_missing, () => TEXT.native_library_missing.explain),
  intel_graphics_driver: graphicsCategory(TEXT.intel_graphics_driver),
  graphics_driver: graphicsCategory(TEXT.graphics_driver),
  corrupted_jar: categoryCopy(TEXT.corrupted_jar, () => TEXT.corrupted_jar.explain),
  loopback_unavailable: categoryCopy(TEXT.loopback_unavailable, () => TEXT.loopback_unavailable.explain),
  jvm_args_invalid: categoryWithDetail(TEXT.jvm_args_invalid),
  native_crash: categoryCopy(TEXT.native_crash, nativeCrashExplain),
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
  const [a, b, c] = labels;
  if (labels.length === 1) return a;
  if (labels.length === 2) return CLUE_COPY.two(a, b);
  if (labels.length === 3) return CLUE_COPY.three(a, b, c);
  return CLUE_COPY.many(a, b, labels.length);
}

/** 标签对应的类别。调用方给的都是 crashCategoryLabel 的结果，各语言的标签两两不同，能倒查回去。 */
function categoryOfLabel(label: string): CrashCategoryName {
  const found = CRASH_CATEGORIES.find((name) => CRASH_CATEGORY[name].label === label);
  if (found === undefined) throw new Error(`「${label}」不是崩溃诊断类别的标签`);
  return found;
}

/**
 * 崩溃通用句式的主干：「日志指向 A 与 B」。native_crash 是退出码兜底，不来自任何一行日志，
 * 线索只有它时写「退出码指向」，否则紧接着的解释「日志中未匹配到已知原因」就和这句对不上。
 * 句末不带句号，由调用方接着拼。
 */
export function cluePointer(labels: readonly string[]): string {
  const categories = labels.map(categoryOfLabel);
  const clues = joinCrashLabels(categories.map((name) => CLUE_COPY.inSentence(name)));
  return categories.every((name) => name === "native_crash") ? CLUE_COPY.exitCodePointsTo(clues) : CLUE_COPY.logPointsTo(clues);
}

export const CRASH_COPY = {
  ...COPY.CRASH_COPY,
  /** 手动触发的崩溃不是故障，这句话顶替「日志指向」的句式。 */
  manualNote: TEXT.manual_debug_crash.explain,
  exitLine: (relative: string, exitCode: number | null, note: ExitCodeNoteDto | null) => {
    if (exitCode === null) return EXIT_LINE.unknown(relative);
    if (note === null) return EXIT_LINE.plain(relative, exitCode);
    if (note.code !== exitCode) throw new Error(`退出码说明 ${note.code} 与退出码 ${exitCode} 对不上`);
    return EXIT_LINE.known(relative, exitCode, note.hex, EXIT_CODE_COPY[note.kind].phrase);
  },
  memoryNote: (currentMb: number, followsGlobal: boolean) => (followsGlobal ? MEMORY_NOTE.global(currentMb) : MEMORY_NOTE.own(currentMb)),
} as const;

// ---------------------------------------------------------------- 诊断包

/** 导出诊断包：实例的崩溃诊断页与「设置 · 关于」共用。 */
export const DIAG_BUNDLE_COPY = {
  ...COPY.DIAG_BUNDLE_COPY,
  exported: (path: string, skipped: number) => ({ title: DIAG_BUNDLE_EXPORTED.title, body: skipped === 0 ? path : DIAG_BUNDLE_EXPORTED.skipped(skipped) }),
} as const;
