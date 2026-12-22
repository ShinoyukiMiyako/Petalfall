// 实例详情页文案的英文译表：日志与历史、崩溃诊断、排查问题 Mod。

import { SETTINGS_SECTION_LABEL } from "../../copy/common.en-US";
import { cluePointer } from "../../copy/crash";
import { formatBytes, formatElapsed, formatMemory } from "../../domain/format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import { GPU_COPY } from "../settings/game-copy.en-US";
import type * as zh from "./logs-copy.zh-CN";

const mods = (n: number) => (n === 1 ? "1 mod" : `${n} mods`);
const rounds = (n: number) => (n === 1 ? "1 round" : `${n} rounds`);
/** n 个文件里除去写了名字的那一个。 */
const otherFiles = (n: number) => (n === 2 ? "1 other file" : `${n - 1} other files`);

// ---------------------------------------------------------------- 日志与历史

export const LOGS_COPY = {
  consoleTitle: "Launch log",
  exportHint: "Exports this instance's redacted logs, crash reports, and mod list regardless of the current filters. Review the contents before sharing.",
  live: (phase) => `Live · ${phase}`,
  sessionEnded: "This session · Ended",
  lastLaunch: (relative) => `Last launch · ${relative}`,
  lastLaunchCrashed: (relative) => `Last launch · ${relative} · Crashed`,
  noRecord: "No launches yet",
  noLatestRecord: "No log found for the last launch",
  levelFilter: "Filter by level",
  sourceFilter: "Filter by source",
  wrapSaveFailed: "Couldn't save “Wrap lines”",
  noLinesForFilter: "No log lines match the current filters",
  emptyTitle: "No log yet",
  emptyBody: "Once the game starts, its output appears here in real time. The full log is kept after the game exits.",
  earlierOnlyTitle: "Earlier launch logs are available",
  earlierOnlyBody: "Choose a launch from the list in the upper-right corner to view its log.",
  noOutputTitle: "No output was recorded for this session",
  noOutputBody: `${APP_NAME_EN} was closed partway through this session, so the output after that wasn't recorded here. The game's own logs are in the logs folder.`,
  error: "Couldn't read the last launch log",
  retry: "Retry",
  earlierLaunch: (relative) => `Earlier launch · ${relative}`,
  earlierLaunchCrashed: (relative) => `Earlier launch · ${relative} · Crashed`,
  earlierError: "Couldn't read the log of this launch",
  sessionPicker: "Choose a launch",
  sessionLabel: (relative, time) => `${relative} · ${time}`,
  sessionHint: (lasted, outcome) => `Lasted ${lasted} · ${outcome}`,
  sessionRunning: "In progress",
  sessionEndUnknown: "End not recorded",
  sessionOutcome: {
    exited: "Exited normally",
    crashed: "Crashed",
    killed: "Ended manually",
    failed: "Launch failed",
    cancelled: "Launch canceled",
  },

  historyTitle: "Change history",
  historySubtitle: (n, rollbackable) => `${n === 1 ? "1 entry" : `${n} entries`} · ${rollbackable} can be rolled back`,
  historyEmptySubtitle: "Installs, updates, and removals are recorded here",
  historyEmptyTitle: "No changes yet",
  historyEmptyBody: "Every mod installed, updated, or removed is recorded here. Updates can be rolled back with one click.",
  historyError: "Couldn't read the change history",
  reverted: "Rolled back",
  rollbackTo: (version) => `Roll back to ${version}`,
  rollback: "Roll back",
  showEarlier: (n) => (n === 1 ? "Show 1 earlier entry" : `Show ${n} earlier entries`),
  installOne: (name) => `Installed ${name}`,
  installMany: (name, n) => `Installed ${name} and ${otherFiles(n)}`,
  updateOf: (name) => `Updated ${name}`,
  removeOne: (name) => `Removed ${name}`,
  removeMany: (name, n) => `Removed ${name} and ${otherFiles(n)}`,
  rollbackOf: (name) => `Rolled back ${name}`,
  rollbackUnknown: "Rolled back an update",
  moreFiles: (n) => `+${n}`,
} satisfies Copy<typeof zh.LOGS_COPY>;

export const HISTORY_KIND_LABEL = {
  install: "Install",
  update: "Update",
  remove: "Removal",
  rollback: "Rollback",
} satisfies Copy<typeof zh.HISTORY_KIND_LABEL>;

// ---------------------------------------------------------------- 崩溃诊断

export const CRASH_PAGE_COPY = {
  copyPath: "Copy log path",
  fullLog: "Full log",
  clueCount: (n) => (n === 1 ? "1 finding" : `${n} findings`),
  clueTail: (labels) => `. ${cluePointer(labels)}.`,
  noClueTail: (explain) => `. ${explain}`,
  stale: (relative) => `This crash happened ${relative}. The game has started normally since then.`,
  runningAgain: "The game is running. If it crashes again, the new diagnosis will appear here.",
  matchedLine: (line) => `Matched log line · Line ${line}`,
  matchedLineIn: (source, line) => `Matched log line · ${source}, line ${line}`,
  exitCodeLine: (code, hex) => `Exit code ${code} (${hex})`,
  scannedTitle: "Files scanned",
  scannedToggle: (n) => (n === 1 ? "1 file scanned" : `${n} files scanned`),
  copyScannedPath: "Copy path",
  warningsTitle: "Warnings from this launch",

  fixesTitle: "Quick fixes",
  fixesSubtitle: "Based on the findings. Any change can be reverted",
  undo: "Undo",
  compareLog: "Check the full log",
  compareLogNote: "If findings fall short, earlier warnings often show the source.",
  open: "Open",
  switchJava: (major) => `Switch to Java ${major}`,
  downloadJava: (major) => `Download Java ${major}`,
  javaNote: (major) => `Sets this instance to the installed Java ${major}`,
  javaDownloadNote: (major) => `Java ${major} isn't installed. This instance will use it once downloaded`,
  javaDone: (major) => `Switched to Java ${major}. Takes effect at next launch`,
  javaValue: (major) => `Java ${major}`,
  javaQueued: "Queued. This instance will use it once downloaded",
  enabledDone: (name) => `Enabled ${name}. Takes effect at next launch`,
  disabledToast: (names) => `Disabled ${names.join(", ")}`,
  enabledToast: (names) => `Enabled ${names.join(", ")}`,
  memoryDone: (mb) => `Set to ${formatMemory(mb)}. Takes effect at next launch`,
  memoryInJvmArgsNote: "Maximum memory is set by -Xmx in the JVM arguments, not the memory setting",
  memoryInGlobalArgsNote: `The additional JVM arguments in Settings > ${SETTINGS_SECTION_LABEL.game} include -Xmx, so the memory setting has no effect`,
  java64Done: "Java is now selected automatically. Takes effect at next launch",
  java64Note: "32-bit Java was used, which can't allocate this much memory",
  jvmArgsNote: {
    instance: "Fix or remove the invalid JVM argument in the instance settings",
    global: `Fix or remove the invalid argument under additional JVM arguments in Settings > ${SETTINGS_SECTION_LABEL.game}`,
    both: `Check the JVM arguments in the instance settings and in Settings > ${SETTINGS_SECTION_LABEL.game}, then fix or remove the invalid one`,
  },
  enableMod: (name) => `Enable ${name}`,
  enableModNote: "The dependency in the log is installed but disabled",
  installDependencyNote: "Finds and installs the dependencies this instance is missing",
  installDependencyQueued: "Queued. Takes effect at next launch once installed",
  searchMod: (detail) => `Search for ${detail}`,
  searchProviderNote: "Find this language provider in Discover for this instance",
  findOnDiscover: "Find in Discover",
  updateLoader: "Update loader",
  updateLoaderNote: "The log asks for a different loader version. The game version stays the same",
  updateLoaderQueued: "Queued. Takes effect at next launch once upgraded",
  findModVersionNote: "Find a compatible version in Discover for this instance",
  viewMods: "View mods",
  viewModNote: (name) => `Other mods need ${name} to start. Update it on the Mods tab instead of disabling it`,
  disableMod: (name) => `Disable ${name}`,
  disableOptifine: "Disable OptiFine",
  disableModNote: "Disable it and launch again to see if the problem persists",
  keepLatest: "Keep latest only",
  keepLatestNote: (n) => `Disables the other ${n === 1 ? "file" : `${n} files`} with this ID (renamed to .disabled, not deleted)`,
  disabledDone: (n) => (n === 1 ? "Disabled 1 file" : `Disabled ${n} files`),
  repairNote: "Rechecks vanilla files and libraries and replaces damaged ones. Worlds aren't affected.",
  repairDone: "Downloading missing files. See Downloads for progress",
  changeGameDir: "Change game directory",
  renameInstance: "Rename instance",
  changeGameDirNote: "The game directory path has non-English or special characters",
  driverSteps: "Show steps",
  driverNote: "Can't be fixed automatically. Follow the steps below",
  driverStep1: "Update the driver from the graphics card manufacturer's website",
  driverStep2:
    "Open the Windows graphics settings (Windows 10: Settings > System > Display > Graphics settings; Windows 11: Settings > System > Display > Graphics) and set java.exe to “High performance”",
  copyJava: "Copy java.exe path",
  switchGpu: "Use dedicated graphics card",
  gpuNote: "The game may be running on integrated graphics",
  gpuDone: "Dedicated graphics card selected. Takes effect at next launch",
  gpuToast: "Switched to the dedicated graphics card",
  gpuToastBody: (highPerformance) =>
    `The game will use ${highPerformance} from the next launch. To change this back, see “${GPU_COPY.title}” in Settings > ${SETTINGS_SECTION_LABEL.java}`,
  graphicsApi: "Graphics API",
  graphicsApiRunning: "Can't change the graphics API while the game is running",
  useOpengl: "Use OpenGL",
  openglNote: "The game may be running on Vulkan",
  openglDone: "Switched to OpenGL. Takes effect at next launch",
  openglAlready: "The graphics API is already OpenGL. Nothing was changed",
  memoryItem: "Memory",
  javaItem: "Java",

  suspectsTitle: "Mods the log points to",
  suspectsSubtitle: "A match is a lead, not proof of fault",
  suspectsNone: "This log doesn't point to a specific mod.",
  noFileName: "No file name in the log",
  notInList: "Not in the list",
  disabledTag: "Disabled",
  suspectDisabledBody: "Launch again to see if the problem persists",

  emptyTitle: "No crashes recorded",
  emptyBody:
    "Recent sessions all exited normally. If the game crashes, this page will show a diagnosis summary, the matched log lines, the mods the log points to, and quick fixes to try.",
  viewLogs: "View launch log",
  error: "Couldn't read the crash report",
  modsError: "Couldn't read the mod list",
  retry: "Retry",
} satisfies Copy<typeof zh.CRASH_PAGE_COPY>;

export const BISECT_COPY = {
  title: "Find the problem mod",
  subtitle: "Tests a copy. The original isn't affected",

  // ---- 开始前
  intro: "Launches a copy of the instance repeatedly, disabling mods batch by batch, to find the smallest set of mods that causes this startup crash.",
  estimate: (enabled, n) => `${mods(enabled)} enabled, about ${rounds(n)} expected`,
  lateCrash: "This crash happened more than 5 minutes after launch, so the problem may only appear after entering a world. Testing can only reproduce crashes during startup.",
  start: "Start testing",
  blocked: {
    loading: "This instance is starting. Testing is available after the game exits",
    running: "This instance is running. Testing is available after the game exits",
    otherLoading: (name) => `“${name}” is starting. Testing is available once it has started`,
    otherRunning: (name) => `“${name}” is running. Testing is available after the game exits`,
    otherBisect: (name) => `“${name}” is being tested to find its problem mod. Only one test can run at a time`,
    otherDirBisect: (name) => `“${name}” in another game directory is being tested to find its problem mod. Only one test can run at a time`,
    noEnabledMods: "This instance has no enabled mods",
    work: {
      installing: "An installation is writing to this instance's folder. Testing is available when it finishes",
      renaming: "This instance is being renamed. Testing is available when it finishes",
      deleting: "This instance is being deleted",
      moving: "This instance is being moved to another game directory. Testing is available when it finishes",
      cloning: "This instance is being duplicated. Testing is available when it finishes",
    },
  },

  // ---- 开始确认
  confirmTitle: (name) => `Test “${name}” to find the problem mod?`,
  confirmLabel: "Start testing",
  confirmCopy: "Testing runs on a copy of the instance. The files of the original instance won't be changed.",
  confirmWindows: "Game windows will open and close repeatedly. Please leave them alone until testing finishes.",
  confirmOffline: "Test runs use an offline identity, not the signed-in account.",
  confirmDuration: (n) => `About ${rounds(n)} expected, taking roughly as long as launching the game ${n === 1 ? "once" : `${n} times`}. Testing can be stopped at any time.`,
  confirmDurationUnknown: "Testing takes roughly as long as several game launches, depending on the number of mods. It can be stopped at any time.",

  // ---- 进行中
  preparing: "Preparing…",
  copying: "Copying the instance…",
  copyProgress: (copied, total) => `${formatBytes(copied)} of ${formatBytes(total)} copied`,
  copyLabel: "Copying the instance",
  trialTitle: (index, kind) => `Round ${index} · ${TRIAL_KIND_LABEL[kind]}`,
  trialScopeStarting: (enabled, suspects) => `${mods(enabled)} enabled · ${suspects} suspected · Starting the game…`,
  trialScopeRunning: (enabled, suspects) => `${mods(enabled)} enabled · ${suspects} suspected · Game running`,
  between: "Preparing the next round…",
  cleaning: "Deleting the copy…",
  trialsDone: (n) => `${rounds(n)} completed`,
  stop: "Stop testing",
  stopping: "Stopping…",

  // ---- 结论
  foundTitle: (n) => `Found ${mods(n)} causing the crash`,
  foundVerified: "In a rerun with the following mods disabled, the game no longer crashed.",
  foundUnverified: "A rerun with the following mods disabled still failed, so this result may be wrong. Disable mods one at a time on the Mods tab to find the cause.",
  culprits: "Mods causing the crash",
  dependents: "Mods that depend on them, to be disabled as well",
  disable: "Disable these mods",
  disableTitle: (n) => `Disable ${mods(n)}?`,
  disableList: (names) => `To be disabled: ${names.join(", ")}.`,
  disableBody: "The files will be renamed to .disabled, not deleted. Disabled mods can be enabled again on the Mods tab.",
  disableConfirm: "Disable",
  disabledNote: (n) => `Disabled ${mods(n)}. Takes effect at next launch`,
  undo: "Undo",
  narrowedTitle: (n) => `Narrowed down to ${mods(n)}`,
  narrowedBody: "All rounds have been used. The problem is among the following mods. Disable them one at a time on the Mods tab to find the cause.",
  suspects: "Suspected mods",
  goMods: "Go to the Mods tab",
  notReproducedTitle: "The copy didn't crash",
  notReproducedBody: "The copy started normally with all mods enabled. The crash may be related to a world or a server, or it may be intermittent.",
  notModRelatedTitle: "The crash isn't related to mods",
  notModRelatedBody: "The game still crashes with all mods disabled. Follow the findings on the left to check the graphics driver, Java, and memory.",
  windowClosedTitle: "Testing was interrupted",
  windowClosedBody: "A game window was closed during a test run, so testing stopped here. To continue, test again, and please leave the game windows alone until testing finishes.",
  memoryNote: "Some test runs ran out of memory. Disabling any large mod can make this kind of crash go away for a while, so adjust the memory first, following the findings.",
  rerun: "Test again",
  trialsToggle: (n) => `Round details · ${rounds(n)}`,
  trialIndex: (index) => `Round ${index}`,
  trialEnabled: (n) => `${n} enabled`,
  trialDuration: (ms) => formatElapsed(ms),
  trialClues: (labels) => labels.join(", "),
  noClues: "No findings",
  logsDir: "Test run logs",
  logsDirNote: `Deleted when the next test starts or when ${APP_NAME_EN} next opens`,
  copyLogsDir: "Copy log folder path",

  // ---- 失败
  failedTitle: "Testing failed",
  retry: "Retry",
  dismiss: "Close",

  // ---- 外层统一错误处理的标题
  startError: "Couldn't start testing",
  stopError: "Couldn't stop testing",
  disableError: "Couldn't disable the mods",
  enableError: "Couldn't enable the mods",
} satisfies Copy<typeof zh.BISECT_COPY>;

export const TRIAL_KIND_LABEL = {
  baseline: "Reproducing the crash",
  no_mods: "All mods disabled",
  search: "Binary search",
  verify: "Confirming the result",
} satisfies Copy<typeof zh.TRIAL_KIND_LABEL>;

export const VERDICT_LABEL = {
  reproduced: "Reproduced",
  passed: "Passed",
  other_failure: "Different crash",
} satisfies Copy<typeof zh.VERDICT_LABEL>;
