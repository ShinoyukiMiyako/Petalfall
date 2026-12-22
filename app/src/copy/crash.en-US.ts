// 崩溃诊断文案的英文译表，与 crash.zh-CN.ts 逐项对应。

import { formatMemory } from "../domain/format";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type { CrashCategoryName } from "./crash";
import type * as zh from "./crash.zh-CN";

// ---------------------------------------------------------------- 崩溃诊断

export const CRASH_SOURCE_LABEL = {
  session_log: "Session log",
  crash_report: "Crash report",
  hs_err: "JVM error log",
  exit_code: "Exit code",
} satisfies Copy<typeof zh.CRASH_SOURCE_LABEL>;

export const EXIT_CODE_COPY = {
  access_violation: {
    phrase: "access violation",
    explain: "The game process read or wrote memory it isn't allowed to access. This usually involves the graphics driver, Java itself, or mods with native libraries.",
  },
  stack_buffer_overrun: {
    phrase: "process aborted",
    explain: "The process aborted itself. Java often exits with this code after a fatal error. The JVM error log usually has more to go on.",
  },
  generic_failure: {
    phrase: "exited with an error",
    explain: "Exit code 1 only means that the process exited with an error. Check the log for the specific cause.",
  },
} satisfies Copy<typeof zh.EXIT_CODE_COPY>;

export const CRASH_CATEGORY_TEXT = {
  manual_debug_crash: {
    label: "Triggered manually",
    title: "Are you serious…?",
    explain: "This crash was triggered manually by holding F3+C for ten seconds. There's nothing wrong with the game itself.",
  },
  java_version_mismatch: {
    label: "Java version mismatch",
    title: "The Java version doesn't match the game or a mod",
    explain: (currentJava, requiredJava) => `This session used Java ${currentJava}, but the log shows something that needs Java ${requiredJava}.`,
  },
  out_of_memory: {
    label: "Out of memory",
    title: "The game ran out of memory",
    explain: (maxMemoryMb) => `Maximum memory was ${formatMemory(maxMemoryMb)} for this session, and the log shows that it ran out.`,
  },
  dependency_version_mismatch: {
    label: "Dependency version mismatch",
    title: "A dependency has the wrong version",
    explain: "The log shows that a dependency is installed, but its version doesn't match.",
    explainNamed: (mod) => `The log indicates that ${mod} is installed, but its version doesn't match.`,
  },
  missing_dependency: {
    label: "Missing dependency",
    title: "A dependency is missing",
    explain: "The log shows a mod whose dependency is missing or doesn't meet the version requirement.",
    explainNamed: (mod) => `The log indicates that ${mod} is missing.`,
  },
  mixin_failure: {
    label: "Mixin injection failed",
    title: "Mod injection failed",
    explain: "This often happens when two mods conflict with each other, or when a mod doesn't support the current game version.",
  },
  duplicate_mod: {
    label: "Duplicate mod",
    title: "The same mod is installed more than once",
    explain: (mod) => `The log indicates that ${mod} has more than one file. Keep only one version.`,
  },
  missing_language_provider: {
    label: "Missing language provider",
    title: "A language provider that a mod needs isn't installed",
    explain: "The log indicates that a mod is missing the language provider it needs.",
    explainForgeBuiltin: (provider) => `The log indicates that a mod was made for a different version of Forge. That mod needs ${provider}.`,
    explainNamed: (provider) => `The log indicates that the language provider ${provider} is missing. The provider is itself a mod.`,
  },
  game_version_mismatch: {
    label: "Version mismatch",
    title: "A mod needs a different game or loader version",
    explain: "The log shows a mod that doesn't support the current game or loader version.",
    explainNamed: (mod) => `The log indicates that ${mod} needs a different version of Minecraft or the loader.`,
  },
  optifine_incompatible: {
    label: "OptiFine incompatible",
    title: "OptiFine is incompatible with the current loader",
    explain:
      "The log indicates that OptiFine doesn't match this instance's loader version. OptiFine only supports specific versions of Forge and NeoForge, and on Fabric and Quilt it also needs a separate adapter mod.",
  },
  native_library_missing: {
    label: "Missing native library",
    title: "Couldn't load a native library",
    explain: "A native library the game needs wasn't extracted or loaded correctly. This finding is also common when the game directory path has non-English or special characters.",
  },
  intel_graphics_driver: {
    label: "Intel graphics driver",
    title: "Intel integrated graphics driver error",
    explain: "The log points to the Intel integrated graphics driver. Update the driver first, then try switching the game to the dedicated graphics card.",
    explainNamed: (file) => `The log points to ${file}, an Intel integrated graphics driver file. Update the driver first, then try switching the game to the dedicated graphics card.`,
    cause: "The log points to the Intel integrated graphics driver.",
    causeNamed: (file) => `The log points to ${file}, an Intel integrated graphics driver file.`,
  },
  graphics_driver: {
    label: "Graphics driver",
    title: "Graphics driver or graphics API unavailable",
    explain: "The game couldn't create a window. This usually happens when the graphics driver is too old, or when the game runs on integrated graphics.",
    explainNamed: (file) => `The log points to ${file}, a graphics driver file. Update the driver first, then try switching the game to the dedicated graphics card.`,
    explainNvidia: (file) => `The log points to ${file}, an NVIDIA graphics driver file. Update the graphics driver, then try again.`,
    cause: "The game couldn't create a window. This usually happens when the graphics driver is too old, or when the game runs on integrated graphics.",
    causeNamed: (file) => `The log points to ${file}, a graphics driver file.`,
  },
  corrupted_jar: {
    label: "Damaged file",
    title: "A game or mod file is damaged",
    explain: "A .jar file is incomplete or has been modified.",
  },
  loopback_unavailable: {
    label: "Local connection failed",
    title: "Java couldn't open a local connection",
    explain: `Mods that use the network can't start. When ${APP_NAME_EN} is started from a packaged app, such as some AI tools and terminals, Windows redirects files written to the temporary folder, so Java can't connect to itself. Open ${APP_NAME_EN} directly from the Start menu and try again, or set the TEMP environment variable to a folder outside AppData. This problem also appears when security software blocks the connection.`,
  },
  jvm_args_invalid: {
    label: "Invalid JVM arguments",
    title: "Java doesn't accept these JVM arguments",
    explain: "The log points to the custom JVM arguments, and Java couldn't start. Correct or delete the invalid arguments in the instance settings, then try again.",
    explainNamed: (arg) => `The log points to the JVM argument ${arg}. Java doesn't recognize it and couldn't start. Correct or delete the argument in the instance settings, then try again.`,
  },
  native_crash: {
    label: "Abnormal exit",
    title: "The game process exited abnormally",
    explainException: (code) =>
      `The JVM recorded exception ${code}, and the process crashed in native code. The log doesn't contain anything more specific. This problem usually involves the graphics driver, Java itself, or mods with native libraries. Try updating the graphics driver first, then try a different Java version.`,
    explainKnownException: (code, phrase) =>
      `The JVM recorded exception ${code} (${phrase}), and the process crashed in native code. The log doesn't contain anything more specific. This problem usually involves the graphics driver, Java itself, or mods with native libraries. Try updating the graphics driver first, then try a different Java version.`,
    explainExitCode: (hex, phrase) =>
      `The exit code is ${hex} (${phrase}), and no known cause was found in the log. This problem usually involves the graphics driver, Java itself, or mods with native libraries. Try updating the graphics driver first, then try a different Java version.`,
  },
} satisfies Copy<typeof zh.CRASH_CATEGORY_TEXT>;

export const explainWithOpengl: Copy<typeof zh.explainWithOpengl> = (cause) =>
  `${cause} Change the graphics API to OpenGL and try again. The setting is in the game under Options > Video Settings > Graphics API. If the game still crashes, update the graphics driver.`;

/** 各类别接在「The log points to」后面的写法。 */
const CLUE_IN_SENTENCE: Readonly<Record<CrashCategoryName, string>> = {
  manual_debug_crash: "a manually triggered crash",
  java_version_mismatch: "a Java version mismatch",
  out_of_memory: "an out-of-memory error",
  dependency_version_mismatch: "a dependency version mismatch",
  missing_dependency: "a missing dependency",
  mixin_failure: "a failed Mixin injection",
  duplicate_mod: "a duplicate mod",
  missing_language_provider: "a missing language provider",
  game_version_mismatch: "a game or loader version mismatch",
  optifine_incompatible: "an OptiFine incompatibility",
  native_library_missing: "a missing native library",
  intel_graphics_driver: "the Intel graphics driver",
  graphics_driver: "the graphics driver",
  corrupted_jar: "a damaged file",
  loopback_unavailable: "a failed local connection",
  jvm_args_invalid: "invalid JVM arguments",
  native_crash: "an abnormal exit",
};

export const CLUE_COPY = {
  inSentence: (category) => CLUE_IN_SENTENCE[category],
  two: (a, b) => `${a} and ${b}`,
  three: (a, b, c) => `${a}, ${b}, and ${c}`,
  many: (a, b, total) => `${a}, ${b}, and ${total - 2} more`,
  logPointsTo: (clues) => `The log points to ${clues}`,
  exitCodePointsTo: (clues) => `The exit code points to ${clues}`,
} satisfies Copy<typeof zh.CLUE_COPY>;

export const EXIT_LINE = {
  unknown: (relative) => `Crashed ${relative} · Exit code unknown`,
  plain: (relative, exitCode) => `Crashed ${relative} · Exit code ${exitCode}`,
  known: (relative, exitCode, hex, phrase) => `Crashed ${relative} · Exit code ${exitCode} (${hex}, ${phrase})`,
} satisfies Copy<typeof zh.EXIT_LINE>;

export const MEMORY_NOTE = {
  own: (currentMb) => `Maximum memory: ${formatMemory(currentMb)}. Changes this instance only`,
  global: (currentMb) => `Maximum memory: ${formatMemory(currentMb)} (global setting). Changes this instance only`,
} satisfies Copy<typeof zh.MEMORY_NOTE>;

export const CRASH_COPY = {
  noClueTitle: "No known cause found",
  noClueExplain: "Check the full log. Warnings logged before the crash often show where the problem started.",
  clueIndex: (n) => `Finding ${n}`,
  raiseMemory: (targetMb) => `Increase to ${formatMemory(targetMb)}`,
  memoryAtCap: (totalMb) => `Already at the most this computer can allocate (${formatMemory(totalMb)} of physical memory). Close other programs, or use fewer mods and high-resolution resource packs`,
  lowerMemory: (targetMb) => `Reduce to ${formatMemory(targetMb)}`,
  lowerMemoryNote: (currentMb) => `This computer doesn't have enough free memory to allocate ${formatMemory(currentMb)}`,
  use64BitJava: "Use 64-bit Java",
  openInstanceSettings: "Open instance settings",
} satisfies Copy<typeof zh.CRASH_COPY>;

// ---------------------------------------------------------------- 诊断包

export const DIAG_BUNDLE_COPY = {
  action: "Export diagnostics",
  dialogTitle: "Export diagnostics",
  filter: "Diagnostic bundle (*.zip)",
  failed: "Couldn't export the diagnostic bundle",
  instanceHint: "Bundles this instance's logs, crash reports, and mod list. Tokens, player names, user folders, and IP addresses are hidden. Check the contents before sharing",
  launcherHint: `Bundles ${APP_NAME_EN}'s logs and system information. Tokens, player names, user folders, and IP addresses are hidden. Check the contents before sharing`,
} satisfies Copy<typeof zh.DIAG_BUNDLE_COPY>;

export const DIAG_BUNDLE_EXPORTED = {
  title: "Diagnostic bundle exported",
  skipped: (n) => `${n === 1 ? "1 item" : `${n} items`} couldn't be included. See summary.txt in the bundle for the reasons`,
} satisfies Copy<typeof zh.DIAG_BUNDLE_EXPORTED>;
