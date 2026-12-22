// 设置页文案的英文译表：Java 与显卡、游戏、依赖版本与插件。

import { formatBytes } from "../../domain/format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./game-copy.zh-CN";

const instances = (n: number) => (n === 1 ? "1 instance" : `${n} instances`);
const versions = (n: number) => (n === 1 ? "1 version" : `${n} versions`);

// ---------------------------------------------------------------- Java

const majorsAfter = (majors: readonly number[]) => (majors.length === 0 ? "" : ` (${majors.map((m) => `Java ${m}`).join(", ")})`);
const listFormat = new Intl.ListFormat("en-US", { type: "conjunction" });

export const JAVA_COPY = {
  title: "Java runtimes",
  subtitle: "For instances set to “Automatic”. Each can still use its own Java",
  rescan: "Rescan",
  autoDownload: "Download Java automatically",
  autoDownloadDesc: "Downloads the right version if no matching runtime is found at launch. Managed Java is updated automatically while no game is running",
  defaultJava: "Default Java",
  auto: "Automatic",
  recommended: "Recommended",
  autoDesc: {
    download: (majors: readonly number[]) => `Uses the major version that matches each instance's game version${majorsAfter(majors)}. Missing versions are downloaded automatically.`,
    prompt: (majors: readonly number[]) => `Uses the major version that matches each instance's game version${majorsAfter(majors)}. If one is missing, you'll be prompted to install it.`,
  },
  runtime: (major: number) => `Java ${major}`,
  bits64: "64-bit",
  bits32: "32-bit",
  users: (n: number, major: number) => `${instances(n)} ${n === 1 ? "needs" : "need"} Java ${major}`,
  noUsers: "No instances need this version",
  pinnedNote:
    "With one Java as the default, instances that need another major version (1.12.2 needs Java 8, 1.21 needs Java 21) will fail to launch unless you choose a Java in their settings.",
  pinnedMissing: "Default Java not found, so instances that use the global setting will fail to launch",
  useAuto: "Switch to automatic",
  pickAgain: "Choose again",
  majorList: (majors: readonly number[]) => listFormat.format(majors.map((m) => `Java ${m}`)),
  missingAuto: (list: string) => `Missing ${list}. The download starts automatically the first time an affected instance is launched.`,
  missingManual: (list: string) => `Missing ${list}. Affected instances will fail to launch. Download manually below, or turn on “Download Java automatically”.`,
  missingPinned: (list: string) => `Missing ${list}. Java isn't downloaded automatically while the default is fixed. Download manually below, then choose a Java in the instance's settings.`,
  bits32Note: "32-bit Java can use only about 1.5 GB of memory, so instances with mods can easily run out.",
  scanDone: (n: number) => `Scan finished: ${n} Java ${n === 1 ? "runtime" : "runtimes"} found`,
  scanDiff: (added: number, removed: number) => `${added} new, ${removed} no longer found`,
  scanFailed: "Couldn't scan for Java",
  emptyTitle: "No Java found on this computer",
  emptyAuto: "It will be downloaded automatically on first launch",
  emptyManual: "Download it below",
  downloadTitle: "Download a runtime",
  downloadMajor: "Major version to download",
  download: "Download",
  scanPending: "Scanning this computer for Java. Missing versions are known only after the scan finishes",
  managedInstalled: (major: number) => `Managed Java ${major} is already installed`,
  majorUsers: (n: number) => `Needed by ${instances(n)}`,
  noMajors: "No instances need a Java download yet. Once you create instances, the major versions they need will be listed here.",
  enqueued: (major: number) => `Added to the download queue: Java ${major}`,
  updatesTitle: "Managed Java updates",
  updatesDesc: "The current version is replaced only after the new one is downloaded and verified to run",
  versionChange: (from: string, to: string) => `${from} → ${to}`,
  update: "Update",
  updateEnqueued: (major: number) => `Added to the download queue: update Java ${major}`,
  updatesFailed: "Couldn't check for Java updates",
  add: "Add Java",
  added: (major: number) => `Java ${major} added`,
  addedBody: (vendor: string, version: string) => `${vendor} ${version}`,
  addFailed: "Couldn't add Java",
  pickFailed: "Couldn't open the file picker",
  incomplete: "Incomplete",
  missingFiles: (files: readonly string[]) => `Missing ${files.join(", ")}, so automatic selection skips this runtime`,
  manualTitle: "Manually added Java",
  manualDesc: "Removing an entry only deletes the record and doesn't affect files on disk",
  manualDetail: (major: number, vendor: string, version: string) => `Java ${major} · ${vendor} ${version}`,
  unrecognized: "Not recognized",
  unrecognizedDesc: "Java can't be recognized at this location right now. The files may have been moved",
  remove: "Remove",
  removed: "Manually added Java removed",
  defaultReset: "Default Java set back to automatic",
  removeFailed: "Couldn't remove Java",
} satisfies Copy<typeof zh.JAVA_COPY>;

export const GPU_COPY = {
  title: "Graphics card",
  subtitle: `The graphics card used by games launched from ${APP_NAME_EN}`,
  toggle: "Use the dedicated graphics card for games",
  descSwitchable: (name: string) => `Before each launch, sets the Java being used to “High performance” in Windows graphics settings, so the game runs on ${name}`,
  descSingle: "Only one graphics card was found on this computer, so turning this on won't change the card used",
  descLoading: "Reading graphics card information…",
  descGeneric: "Before each launch, sets the Java being used to “High performance” in Windows graphics settings",
  dualNote: (powerSaving: string, highPerformance: string) =>
    `This computer has two graphics cards: ${powerSaving} and ${highPerformance}. Laptops often run games on the power-saving card by default, which lowers the frame rate noticeably.`,
  revertNote:
    "Turning this off doesn't undo the settings already written to Windows. To change them back, please go to Windows Settings > System > Display > Graphics (Windows 10: System > Display > Graphics settings) and set java.exe to “Let Windows decide”.",
  readFailed: "Couldn't read graphics card information",
} satisfies Copy<typeof zh.GPU_COPY>;

// ---------------------------------------------------------------- 游戏

export const MEMORY_COPY = {
  title: "Memory",
  subtitle: (total: string) => `This computer has ${total}. The value here is the default for all instances`,
  auto: "Allocate automatically",
  autoDesc: (current: string) => `Estimated from each instance's mod count and the amount its modpack recommends. ${current}`,
  currentInstance: (name: string, summary: string) => `Current instance “${name}”: ${summary}`,
  noInstance: (recommended: string) => `No current instance, so this is estimated for Vanilla: ${recommended} recommended`,
  max: "Maximum memory",
  available: (mb: string) => `${mb} free now`,
  custom: (n: number) => (n === 1 ? "1 instance uses custom memory and isn't affected by this setting" : `${n} instances use custom memory and aren't affected by this setting`),
  overAvailable: (value: string, available: string) =>
    `The ${value} allocated to the game is more than the ${available} of memory free now. The game can stutter when many other apps, such as browsers and voice chat, are open.`,
  readFailed: "Couldn't read this computer's memory information",
} satisfies Copy<typeof zh.MEMORY_COPY>;

export const ISOLATION_COPY = {
  title: "Version isolation",
  setting: "Isolation level",
  note: "Worlds in existing instances won't be moved.",
  recommended: "Recommended",
  confirmTitle: "Change isolation level?",
  confirmIsolated: (count, saves) =>
    count === 1
      ? `1 instance will switch to its own folder, and the worlds in ${saves} will no longer appear in it. Those worlds stay where they are and can be imported from the instance's Worlds card if needed.`
      : `${count} instances will switch to their own folders, and the worlds in ${saves} will no longer appear in them. Those worlds stay where they are and can be imported from each instance's Worlds card if needed.`,
  confirmShared: (count) =>
    count === 1
      ? "1 instance will switch to the shared .minecraft, and the configs and game options in its folder will no longer take effect."
      : `${count} instances will switch to the shared .minecraft, and the configs and game options in their folders will no longer take effect.`,
  confirmBody: (sentences) => sentences.join(" "),
  confirmLabel: "Change level",
} satisfies Copy<typeof zh.ISOLATION_COPY>;

export const ISOLATION_LEVEL = {
  disabled: {
    label: "No isolation",
    desc: "One shared directory, except for instances with their own mods or saves. Mods and configs may conflict",
  },
  mod_loaders_only: { label: "Modded only", desc: "Each instance with a loader has its own directory. Vanilla instances share one" },
  non_release_only: { label: "Non-release only", desc: "Snapshots and old alpha and beta versions each have their own directory. Release versions share one" },
  mod_loaders_and_non_release: {
    label: "Modded and non-release",
    desc: "Snapshots and instances with a loader each have their own directory. Vanilla release versions share one",
  },
  all: { label: "Full isolation", desc: "Each instance uses its own .minecraft. Instances never affect each other, but this uses the most space" },
} satisfies Copy<typeof zh.ISOLATION_LEVEL>;

export const NEW_INSTANCE_TEXT = {
  title: "New instances",
  template: "Use default settings",
  templateDesc:
    "When you create an instance or import a modpack, automatically adds your saved default settings (key binds and render distance in options.txt, the server list in servers.dat, and OptiFine option files) to the new instance. Files already in the instance stay unchanged. When this is off, default settings are never applied, but the saved ones are kept.",
  manageTitle: "Current default settings",
  sourceSaved: (relative: string) => ({ before: "From “", after: `”, saved ${relative}` }),
  sourceUnsaved: { before: "From “", after: "”" },
  unknownSource: "Default setting files saved in the data folder",
  files: (names: readonly string[]) => `${names.length === 1 ? "Included file" : "Included files"}: ${names.join(", ")}`,
  absent: "No default settings yet. Save them from an existing instance.",
  noInstancesHint: "No instances in this game directory yet. Launch a game once to save its settings.",
  noReadyInstancesHint: "Existing instances are still installing. Wait for installation to finish.",
  readFailed: "Couldn't read the default settings",
  instanceLabel: "Instance to save default settings from",
  noInstancesPlaceholder: "No instances available",
  noInstancesReason: "No instances in the current game directory",
  noReadyInstancesReason: "Existing instances are still installing",
  save: "Save as default",
  clear: "Clear",
  busy: {
    installing: "Can't save while an installation is writing to this instance's folder",
    renaming: "Can't save while this instance is being renamed",
    deleting: "This instance is being deleted",
    moving: "Can't save while this instance is being moved to another game directory",
    cloning: "Can't save while this instance is being duplicated",
  },
} satisfies Copy<typeof zh.NEW_INSTANCE_TEXT>;

export const GAME_DIR_COPY = {
  title: "Game directory",
  subtitle: "Versions, libraries, and shared assets are stored here. Worlds are separated by isolation level",
  copyPath: "Copy path",
  openFolder: "Open folder",
  change: "Change",
  othersTitle: "Other folders",
  othersDesc: "You can keep several .minecraft folders. After you switch, the Library shows the instances in that folder. Removing one only deletes the record and leaves the files on disk unchanged",
  rediscover: "Search again",
  unavailable: "Unavailable",
  unavailableTip: "This location can't be accessed right now, but its record is kept",
  switch: "Switch",
  remove: "Remove",
  discoveredTitle: "Folders found but not added",
  add: "Add",
  dataDir: "Data folder",
  addFailed: "Couldn't add the folder",
  removeFailed: "Couldn't remove the folder",
  pickFailed: "Couldn't open the folder picker",
  dirsFailed: "Couldn't read the list of game directories",
  discoverFailed: "Couldn't look for folders from other launchers",
} satisfies Copy<typeof zh.GAME_DIR_COPY>;

export const WORLD_BACKUP_COPY = {
  title: "World backups",
  subtitle: "Backups are stored in the game directory and are kept when you delete an instance",
  auto: "Automatic backups",
  autoDesc: "Backs up each world played in the session after the game exits",
  keep: "Keep per world",
  keepDesc: "Only automatic backups are cleaned up. Manual backups are always kept",
  keepOption: (n: number) => (n === 1 ? "1 backup" : `${n} backups`),
  total: "Total size limit",
  totalDesc: "When the limit is exceeded, the oldest automatic backups are deleted first",
  totalOption: (gb: number) => `${gb} GB`,
  pruneOff: "Nothing is cleaned up while automatic backups are off",
} satisfies Copy<typeof zh.WORLD_BACKUP_COPY>;

// ---------------------------------------------------------------- 依赖版本

export const HIDDEN_VERSIONS_TEXT = {
  title: "Base versions",
  subtitle: "Vanilla and loader versions not shown in the Library, mostly from modpack imports",
  summary: (count: number, bytes: number) => `${versions(count)}, ${formatBytes(bytes)} in total`,
  summaryWithUnused: (count: number, bytes: number, unused: number, unusedBytes: number) =>
    `${versions(count)}, ${formatBytes(bytes)} in total, including ${unused} that no instance uses (${formatBytes(unusedBytes)})`,
  sizeNote: "Sizes cover version folders only, not shared libraries and assets",
  clean: "Clean up",
  nothingToClean: "No versions to clean up",
  emptyTitle: "No base versions",
  emptyBody: "Vanilla and loader versions installed by modpack imports will be listed here",
  broken: "Incomplete files",
  busy: "In use",
  unused: "Not used by any instance",
  usedByOne: (name: string) => `Used by “${name}”`,
  usedByTwo: (first: string, second: string) => `Used by “${first}” and “${second}”`,
  usedByMany: (first: string, second: string, total: number) => `Used by “${first}”, “${second}”, and ${total - 2} more`,
  inheritedOnly: "Other versions inherit from this one",
  readFailed: "Couldn't read the base versions",
  confirmTitle: "Clean up base versions?",
  confirmLead: (count: number, bytes: number) =>
    count === 1 ? `This version folder (${formatBytes(bytes)}) will be moved to the Recycle Bin:` : `These ${count} version folders (${formatBytes(bytes)} in total) will be moved to the Recycle Bin:`,
  confirmTail: "Folders can be restored from the Recycle Bin if needed. Importing a modpack that uses these versions will download them again.",
  confirmLabel: (count: number) => `Clean up ${versions(count)}`,
  cleanFailed: (id: string) => `Couldn't clean up “${id}”`,
  cleaned: (count: number) => `${count} base ${count === 1 ? "version" : "versions"} cleaned up`,
  cleanedBody: (bytes: number) => `${formatBytes(bytes)} moved to the Recycle Bin`,
} satisfies Copy<typeof zh.HIDDEN_VERSIONS_TEXT>;

// ---------------------------------------------------------------- Disk usage

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);

export const DISK_USAGE_TEXT = {
  title: "Disk usage",
  subtitle: `Space used by the current game directory and by ${APP_NAME_EN} itself`,
  recalc: "Recalculate",
  readFailed: "Couldn't calculate disk usage",
  total: (bytes: number) => `${formatBytes(bytes)} in total`,
  gameDirTitle: "Game directory",
  instances: (count: number) => `Instances (${count})`,
  baseVersions: "Base versions",
  libraries: "Libraries",
  assets: "Assets",
  other: "Other files",
  otherNote: "Includes worlds and mods shared by instances without version isolation, plus logs, screenshots, and similar files",
  instancesTitle: "Instances",
  instancesShowAll: (count: number) => `Show all ${count}`,
  instancesShowLess: "Show less",
  launcherTitle: `${APP_NAME_EN} files`,
  java: "Java",
  worldBackups: "World backups",
  cache: "Cache",
  cleanCache: `Clear ${APP_NAME_EN} cache`,
  cacheDesc: "Files will be downloaded again as needed.",
  cacheEmpty: "The cache is empty",
  cacheTitle: `Clear ${APP_NAME_EN} cache?`,
  cacheConfirm: "Clear cache",
  cacheDone: `${APP_NAME_EN} cache cleared`,
  cacheSkipped: (count: number) => (count === 1 ? "1 cache folder wasn't cleared" : `${count} cache folders weren't cleared`),
  cacheSkippedLine: {
    linked: (path: string) => `${path}: this folder is a directory junction or symbolic link`,
    protected: (path: string) => `${path}: this folder overlaps with instance, world, or similar folders`,
  },
  cacheFailed: `Couldn't clear ${APP_NAME_EN} cache`,
  cacheBody: (bytes: number) => `About ${formatBytes(bytes)} of cached files will be deleted permanently. Files will be downloaded again as needed.`,
  unusedTitle: "Unused files",
  unusedDesc: "Libraries and assets that no version uses, including versions installed by other launchers",
  unusedSome: (count: number, bytes: number) => `${files(count)}, ${formatBytes(bytes)} in total`,
  unusedNone: "No unused files",
  clean: "Clean up",
  nothingToClean: "No files to clean up",
  unresolvedReason: "Can't tell which files some versions use, so nothing can be cleaned up yet",
  busyReason: "A game is running, or an instance is being installed, moved, or duplicated. You can clean up once that finishes",
  unresolvedTitle: "Can't tell which files are unused",
  unresolvedVersionJson: (id: string) => `“${id}”: the version JSON can't be read`,
  unresolvedMissingParent: (id: string) => `“${id}”: an inherited version is missing`,
  unresolvedFiles: (id: string) => `“${id}”: an inherited version can't be read or the asset index is damaged`,
  unresolvedWhere: {
    instance: (line: string) => `${line}. Repair or delete this instance in the Library`,
    base_version: (line: string) => `${line}. Clean up this version under “Base versions” first`,
    base_version_in_use: (line: string) => `${line}. Repair or delete the instances that inherit this version in the Library`,
    linked: (line: string) => `${line}. This version is a directory junction in the versions folder and isn't shown in the Library. Repair or remove it in that folder`,
  },
  unresolvedMore: (count: number) => (count === 1 ? "1 more version" : `${count} more versions`),
  unresolvedTail: "Repair or delete these versions, then recalculate.",
  confirmTitle: "Clean up unused files?",
  confirmBody: (count: number, bytes: number) =>
    `${count === 1 ? "1 library or asset file" : `${count} library and asset files`} (${formatBytes(bytes)}) will be deleted. They won't be moved to the Recycle Bin and will be downloaded again when an install or launch needs them. If another game directory shares these libraries and assets through a directory junction, files its versions use will be deleted as well.`,
  confirmLabel: (count: number) => `Clean up ${files(count)}`,
  cleanFailed: "Couldn't clean up unused files",
  cleaned: (count: number) => `${files(count)} cleaned up`,
  cleanedBody: (bytes: number) => `${formatBytes(bytes)} freed`,
  cleanedWithFailures: (bytes: number, failed: number) => `${formatBytes(bytes)} freed. ${files(failed)} couldn't be deleted and ${failed === 1 ? "was" : "were"} skipped`,
  notCleaned: "No files were cleaned up",
  notCleanedBody: "Can't tell which files some versions use",
} satisfies Copy<typeof zh.DISK_USAGE_TEXT>;

// ---------------------------------------------------------------- 插件

export const PLUGINS_COPY = {
  systemTitle: "Plugin system",
  enable: "Enable plugins",
  enableDesc: `When on, you can install and run third-party plugins. When off, ${APP_NAME_EN} doesn't run any plugins or connect to the internet for them`,
  developerMode: "Developer mode",
  developerModeDesc: "Developer mode lets you install plugins that haven't been signed or reviewed. Use it for development only.",
  developerModeNeedsSystem: "Enable plugins first",
  installedTitle: "Installed plugins",
  emptyTitle: "No plugins installed",
  readFailed: "Couldn't read the plugin list",
  // 与来源、发布者指纹同排一行，写全 Version 时指纹排不下
  version: (version: string) => version,
} satisfies Copy<typeof zh.PLUGINS_COPY>;

export const LAUNCH_DEFAULTS_COPY = {
  sync: "Sync to existing instances",
  syncDesc: "Apply the selected instance's game settings to other instances or restore its previous settings.",
  share: "Apply to other instances…",
  restore: "Restore previous settings…",
  window: "Default window and full screen",
  priority: "Individual window size or full-screen settings take precedence.",
  fullscreen: "Launch in full screen",
  size: "Default window size",
  unspecified: "Game default (1280 × 720)",
  custom: "Custom",
  width: "Window width",
  height: "Window height",
  invalidSize: "Width and height must be whole numbers from 1 to 16384",
  saveSize: "Save size",
  launch: "Global launch defaults",
  jvm: "Additional JVM arguments",
  argsDesc: "Added before instance arguments. Separate arguments with spaces or line breaks. Enclose arguments containing spaces in double quotes.",
  invalidArgs: "Check for unmatched double quotes, line breaks within arguments, or null characters",
  saveArgs: "Save arguments",
  reset: "Reset",
  env: "Global environment variables",
  envDesc: "Instance values override global values with the same name.",
  name: "Variable name",
  value: "Value",
  invalidName: "Enter a variable name without an equals sign",
  reserved: `This name is reserved by ${APP_NAME_EN}`,
  duplicate: "An environment variable with this name already exists",
  add: "Add variable",
  remove: "Remove variable",
} satisfies Copy<typeof zh.LAUNCH_DEFAULTS_COPY>;

export const GLOBAL_BACKUPS_COPY = {
  deleted: "Instance deleted",
  title: "All world backups",
  desc: "Includes shared worlds and backups from deleted instances.",
  openFolder: "Open backup folder",
  manage: "Manage all backups…",
  empty: "No world backups in this game folder",
  export: "Export ZIP…",
  exported: "Backup exported",
  target: "Restore to instance",
  targetSource: "Source instance",
  restore: "Restore…",
  noSource: "No source instance is available. Choose an instance above first.",
  noTarget: "Create an instance or wait for installation to finish. ZIP export is still available.",
  remove: "Move to Recycle Bin",
  removeTitle: "Move this backup to the Recycle Bin?",
  removeBody: (world: string, time: string) => `The backup of “${world}” from ${time} will be removed. Existing worlds are unaffected.`,
} satisfies Copy<typeof zh.GLOBAL_BACKUPS_COPY>;
