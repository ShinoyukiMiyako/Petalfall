// 实例详情页 Mod 与设置两个标签页文案的英文表，与 mods-copy.zh-CN.ts 同形。

import { SETTINGS_SECTION_LABEL } from "../../copy/common.en-US";
import { formatBytes, formatMemory, formatRelative } from "../../domain/format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./mods-copy.zh-CN";

const NAME_LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

/** 「A」「A and B」「A, B, and C」。 */
const list = (names: readonly string[]) => NAME_LIST.format(names);

/** 按数目选单复数；0 用复数。 */
const plural = (n: number, one: string, other: string) => (n === 1 ? one : other);

const mods = (n: number) => `${n} ${plural(n, "mod", "mods")}`;
const dependencies = (n: number) => `${n} ${plural(n, "dependency", "dependencies")}`;

// ---------------------------------------------------------------- Mod 管理

export const MODS_COPY = {
  search: "Search mods",
  filterLabel: "Filter by status",
  all: "All",
  enabled: "Enabled",
  disabled: "Disabled",
  outdated: "Updates",
  openFolder: "Open mods folder",
  bisect: "Troubleshoot mods",
  bisectRequiresMods: "Enable at least 2 mods to test them in batches",
  bisectWithoutReport: "Even without a crash report, you can check the launch log or test for mod conflicts in a copy of this instance.",
  updateAll: (n: number) => `Update all · ${n}`,
  checkUpdates: "Check for updates",
  addMod: "Add mod",
  totalUnit: (total: number | null) => (total === 1 ? "mod" : "mods"),
  partialNote: (pack: string, total: number, shown: number) =>
    `The “${pack}” modpack contains ${mods(total)}. Only ${shown} representative ${plural(shown, "mod is", "mods are")} listed here. The rest are managed by the modpack and updated along with it.`,
  completeNote: (enabled: number, disabled: number) => `${enabled} enabled, ${disabled} disabled.`,
  bannerRunning: "The game is running and its mod files are in use. Stop the game to enable, disable, update, or remove mods.",
  bannerInstalling: "This instance is downloading missing files. You can change mods when it finishes.",
  bannerMoving: "This instance is being moved to another game directory. You can change mods when it finishes.",
  bannerCloning: "This instance is being duplicated. You can change mods when it finishes.",
  tableLabel: "Installed mods",
  colMod: "Mod",
  colVersion: "Version",
  colSource: "Source",
  colAuthor: "Author",
  colEnabled: "On",
  colActions: "Actions",
  local: "Local file",
  localUnverifiedTip: "This file doesn't match any file on Modrinth or CurseForge, so its source is unverified",
  dependencyOf: (name: string) => `Dependency of ${name}`,
  updateTo: (version: string) => `Update: ${version}`,
  update: "Update",
  updateLabel: (name: string) => `Update ${name}`,
  toggleLabel: (name: string, enabled: boolean) => (enabled ? `Disable ${name}` : `Enable ${name}`),
  toggleTip: (enabled: boolean) => (enabled ? "Disable" : "Enable"),
  togglePending: "The last enable or disable hasn't finished yet",
  remove: (name: string) => `Remove ${name}`,
  versionUnknown: "Unknown version",
  disabledToast: (name: string) => `Disabled ${name}`,
  disabledToastBody: (fileName: string) => `File renamed to ${fileName}`,
  enabledToast: (name: string) => `Enabled ${name}`,
  offlineCheck: "Couldn't check for updates: you're offline",

  vanillaTitle: "Vanilla instances don't load mods",
  vanillaBody: (name: string) => `“${name}” has no loader installed. To use mods, install a loader on this instance. Its existing worlds stay playable.`,
  vanillaAction: "New instance",
  externalTitle: "Can't install a loader on this instance",
  externalBody: (name: string, loader: string) => `“${name}” has ${loader} installed, so another loader can't be installed. To use mods, create a new instance with a loader.`,
  emptyTitle: "No mods installed",
  emptyBody: "Choose mods in Discover and select this instance when you install them. Dependencies are installed automatically.",
  emptyAction: "Go to Discover",
  noMatchTitle: "No matching mods",
  noMatchQuery: (query: string, partial: boolean) =>
    `None of the listed mods match “${query}”.${partial ? " Modpack mods that aren't listed here aren't searched." : ""}`,
  noMatchFilter: "Try a different filter.",
  clearFilters: "Clear filters",
  errorTitle: "Couldn't read the mod list",

  removeTitle: (name: string) => `Remove ${name}?`,
  removeBody: (fileName: string, size: number) => `${fileName} (${formatBytes(size)}) will be moved to the Recycle Bin. You can restore it from there.`,
  removeDependents: (names: readonly string[]) => `${list(names)} ${plural(names.length, "depends", "depend")} on this mod and may fail to load without it.`,
  removeBroughtIn: (names: readonly string[]) =>
    names.length === 1
      ? `A dependency added by this mod will be kept: ${list(names)}. If you no longer need it, remove it separately.`
      : `Dependencies added by this mod will be kept: ${list(names)}. If you no longer need them, remove them separately.`,
  removeConfirm: "Remove",

  silencedFilter: "Held back",
  colInstalled: "Installed",
  newTag: "New",
  ignoredTag: "Updates ignored",
  pinnedTag: "Version locked",
  more: (name: string) => `More actions for ${name}`,
  ignoreUpdates: "Ignore updates for this mod",
  restoreUpdates: "Resume update checks",
  localNoUpdates: "Local files aren't included in update checks",
  viewDetails: "View details",
  localNoDetails: "This file's source couldn't be identified, so its details can't be opened",
  switchVersion: "Change version…",
  localNoVersions: "This file's source couldn't be identified, so its version can't be changed",
  switchUpdating: "This mod is being updated. Its version can be changed after the update finishes",
  lockVersion: "Lock current version",
  unlockVersion: "Unlock version",
  selectAll: "Select all listed mods",
  selectRow: (name: string) => `Select ${name}`,

  batchSelected: (count: number) => `${count} selected`,
  batchEnable: "Enable",
  batchDisable: "Disable",
  batchUpdate: "Update",
  batchRemove: "Remove",
  batchLock: "Lock version",
  batchUnlock: "Unlock",
  clearSelection: "Clear selection",
  batchAllEnabled: "All selected mods are already enabled",
  batchAllDisabled: "All selected mods are already disabled",
  batchNoUpdates: "No updates available for the selected mods",
  batchAllUpdating: "All selected mods are already being updated",
  batchNoneLockable: "All selected mods already have their version locked or updates ignored",
  batchNoneLocked: "None of the selected mods have their version locked",
  batchRemoveTitle: (count: number) => `Remove ${mods(count)}?`,
  batchRemoveBody: (count: number, size: number) =>
    count === 1
      ? `The selected file (${formatBytes(size)}) will be moved to the Recycle Bin. You can restore it from there.`
      : `The ${count} selected files (${formatBytes(size)} in total) will be moved to the Recycle Bin. You can restore them from there.`,
  batchRemoveDependents: (names: readonly string[]) => `${list(names)} ${plural(names.length, "depends", "depend")} on the selected mods and may fail to load without them.`,
  batchRemoveBroughtIn: (names: readonly string[]) =>
    names.length === 1
      ? `A dependency added by the selected mods will be kept: ${list(names)}. If you no longer need it, remove it separately.`
      : `Dependencies added by the selected mods will be kept: ${list(names)}. If you no longer need them, remove them separately.`,

  packTag: "From modpack",
  packTip: "Provided by the modpack. It will be replaced when the modpack is updated.",
  packModifiedTip: "Changed separately. The next modpack update will switch it back to the modpack's version.",
  removePackNote: "This mod comes from the modpack. If you remove it, the next modpack update will add it back. If you don't want it, disable it instead.",
  batchRemovePackNote: (n: number) =>
    n === 1
      ? "1 selected mod comes from the modpack. If you remove it, the next modpack update will add it back. If you don't want it, disable it instead."
      : `${n} selected mods come from the modpack. If you remove them, the next modpack update will add them back. If you don't want them, disable them instead.`,
} satisfies Copy<typeof zh.MODS_COPY>;

// ---------------------------------------------------------------- Mod 依赖检查

export const DEPS_COPY = {
  title: "Dependency check",
  errorTitle: "Couldn't check dependencies",
  checkFailed: (reason: string) => `Couldn't check dependencies: ${reason}`,
  names: (names: readonly string[]) => names.join(", "),
  retry: "Retry",
  missingTitle: (n: number) => `${n} missing ${plural(n, "dependency", "dependencies")}`,
  missingRow: (id: string, requiredBy: readonly string[]) => `${list(requiredBy)} ${plural(requiredBy.length, "needs", "need")} ${id}, which isn't installed`,
  disabledRow: (id: string, requiredBy: readonly string[], files: readonly string[]) =>
    `${list(requiredBy)} ${plural(requiredBy.length, "needs", "need")} ${id}, but ${list(files)} ${plural(files.length, "is", "are")} disabled`,
  enable: "Enable",
  enableLabel: (name: string) => `Enable ${name}`,
  search: (id: string) => `Search for ${id}`,
  repair: "Install missing dependencies",
  repairTitle: "Install missing dependencies?",
  repairLoading: "Finding the dependencies to install…",
  repairBody: (n: number, size: number | null) =>
    size === null ? `The following dependencies will be installed for ${mods(n)}.` : `The following dependencies will be installed for ${mods(n)}, ${formatBytes(size)} in total.`,
  repairUnresolved: (ids: readonly string[]) => `${list(ids)} can't be installed automatically. Find ${plural(ids.length, "it", "them")} in Discover and install ${plural(ids.length, "it", "them")} manually.`,
  repairNothing: "None of the missing dependencies can be installed automatically. Find them in Discover and install them manually.",
  repairPlanFailed: (reason: string) => `Couldn't determine which dependencies to install: ${reason}`,
  repairClose: "Close",
  repairConfirm: "Install",
  repairFailed: "Couldn't install the missing dependencies",
  versionTitle: (n: number) => `${dependencies(n)} with the wrong version`,
  versionRow: (requiredBy: string, id: string, constraint: string, version: string) => `${requiredBy} needs ${id} ${constraint}, but the installed version is ${version}`,
  duplicateTitle: (n: number) => `${mods(n)} installed more than once`,
  duplicateRow: (id: string, files: readonly string[]) => `${files.length} copies of ${id} are installed: ${files.join(", ")}`,
  orphansTitle: (n: number) => `Dependencies that may no longer be needed · ${n}`,
  orphansBody:
    "These dependencies were installed along with other mods. No mod currently declares a dependency on them, and no mod's code uses them, but scripts or data packs may still use them.",
  removeOrphans: "Remove these dependencies",
  removeOrphansTitle: (n: number) => `Remove ${dependencies(n)}?`,
  removeOrphansBody: (names: readonly string[], size: number) =>
    names.length === 1
      ? `${list(names)} (${formatBytes(size)}) will be moved to the Recycle Bin. You can restore it from there.`
      : `${list(names)} (${formatBytes(size)} in total) will be moved to the Recycle Bin. You can restore them from there.`,
  relationsMenu: "Dependencies",
  relationsTitle: (name: string) => `Dependencies for “${name}”`,
  requiresLabel: "Depends on",
  requiredByLabel: "Required by",
  noRequires: "No dependencies",
  noRequiredBy: "No mods depend on this one",
  notInstalled: (id: string) => `${id} (not installed)`,
  disabledTag: "Disabled",
} satisfies Copy<typeof zh.DEPS_COPY>;

export const UPDATE_PREVIEW_COPY = {
  title: "Update mods",
  subtitle: "Select the mods to update. The old versions will be kept, and you can roll back later from the change history.",
  selectAll: "Select all",
  picked: (picked: number, total: number) => `${picked}/${total} selected`,
  pick: (name: string) => `Select ${name}`,
  versions: (from: string, to: string) => `${from} → ${to}`,
  changelog: "Changelog",
  changelogLabel: (name: string) => `Changelog for ${name}`,
  changelogFailed: "Couldn't get the changelog",
  changelogEmpty: "No changelog was provided for this version",
  retry: "Retry",
  cancel: "Cancel",
  confirm: (count: number) => `Update ${mods(count)}`,
  nonePicked: "Select at least one mod",
  packNote: (n: number) =>
    n === 1
      ? "1 selected mod comes from the modpack. The next modpack update will switch it back to the modpack's version."
      : `${n} selected mods come from the modpack. The next modpack update will switch them back to the modpack's versions.`,
} satisfies Copy<typeof zh.UPDATE_PREVIEW_COPY>;

export const SWITCH_VERSION_COPY = {
  title: (name: string) => `Change the version of ${name}`,
  subtitle: "Versions that fit this instance are listed. The current version will be kept, and you can roll back later from the change history.",
  listLabel: "Available versions",
  current: "Current",
  empty: "No versions fit this instance",
  loadFailed: "Couldn't load the version list",
  truncated: "There are too many files on CurseForge, so only some of them are listed here",
  packNote: "This mod comes from the modpack. After a version change, the next modpack update will switch it back to the modpack's version.",
  cancel: "Cancel",
  confirm: "Change",
  nonePicked: "Select a version",
  alreadyCurrent: "This is already the current version",
} satisfies Copy<typeof zh.SWITCH_VERSION_COPY>;

// ---------------------------------------------------------------- 设置

export const SETTINGS_COPY = {
  runningNote: "The game is running. Changes made here take effect at next launch.",

  appearanceTitle: "Appearance",
  appearanceSubtitle: "The background and cover block of the instance card",
  background: "Card background",
  backgroundFollow: "Default",
  backgroundImage: "Image",
  backgroundFollowNote: (style: string) => `Uses the default background set in Settings > ${SETTINGS_SECTION_LABEL.appearance}, currently “${style}”.`,
  backgroundTextureNote: "Tiles the side texture of the cover block. Shows gradient petals if textures aren't available on this computer.",
  backgroundArtNote: "Draws hills in the colors of the cover block, with petals placed differently for each instance.",
  backgroundImageOptionNote: "Fills the card with a custom image. Shows gradient petals if the image can't be read.",
  backgroundImageTitle: "Background image",
  backgroundImageNote: "Cropped around the center to fill the card. The image is kept when you use another background, so you won't have to choose it again when you switch back.",
  backgroundImageMissing: (inUse: boolean) =>
    inUse
      ? "The image file wasn't found, so the card shows gradient petals for now. Change or remove the image."
      : "The image file wasn't found. You'll need to choose it again when you switch back to “Image”. You can also remove it.",
  changeImage: "Change image",
  removeImage: "Remove image",
  block: "Cover block",
  blockNote: "Shown on the right side of the card, in the sidebar, and in the Library.",
  blockImage: "Custom image",
  pickBlock: "Choose block",
  pickImageFailed: "Couldn't open the image picker",

  memoryTitle: "Memory",
  memorySubtitle: "The maximum memory allocated to the Java virtual machine",
  memoryMode: "Memory allocation",
  follow: "Use global",
  custom: "Set for this instance",
  memorySlider: "Maximum memory",
  followAuto: (summary: string) => `Automatic: ${summary}`,
  followFixed: "Fixed global value",
  globalSettings: "Global settings",
  globalHeapOverride: `The additional JVM arguments in Settings > ${SETTINGS_SECTION_LABEL.game} include -Xmx, so the memory setting here has no effect`,
  belowRecommended: (summary: string) => `${summary}; the current value is low`,
  belowNeed: (mb: number) => `Estimated need: ${formatMemory(mb)}; the current value is still low`,
  enough: (summary: string) => `${summary}; the current value is enough`,
  memoryError: "Couldn't read this computer's memory information",

  javaTitle: "Java runtime",
  javaSubtitle: (mc: string, major: number) => `Minecraft ${mc} requires Java ${major}`,
  javaSubtitleUnknown: "Couldn't read this instance's version, so the required Java is unknown",
  javaSelect: "Java runtime",
  javaAuto: "Automatic",
  javaAutoPick: (major: number, vendor: string) => `Chosen by game version: Java ${major} · ${vendor}`,
  javaAutoGlobal: "Uses the Java specified in global settings",
  javaAutoDownload: (major: number) => `Java ${major} isn't installed and will be downloaded at launch`,
  javaOption: (major: number, vendor: string) => `Java ${major} · ${vendor}`,
  javaFitMatch: " · Match",
  javaFitLower: " · Too old",
  javaIncomplete: (version: string) => `${version} · Incomplete`,
  fitMatch: (major: number) => `Matches the required Java ${major}`,
  fitHigher: (major: number) => `Newer than the required Java ${major}`,
  fitHigherBody: "Newer Java versions work in most cases, but older versions of Forge and some mods will fail with errors.",
  fitLower: (major: number) => `Older than the required Java ${major}, so the game can't launch`,
  fitLowerBody: "Switch to automatic, or install the matching Java version.",
  fitIncomplete: (files: readonly string[]) => `This Java is missing ${list(files)} and may not be fully installed`,
  fitIncompleteBody: "It will still be used at launch. If the launch fails, use a different Java or reinstall this one.",
  fitDownload: (major: number) => `Java ${major} will be downloaded automatically at launch`,
  fitDownloadBody: `It will be stored in ${APP_NAME_EN}'s managed folder and won't affect the Java installed on your system.`,
  fitNoDownload: (major: number) => `Java ${major} isn't installed and automatic downloads are off`,
  fitNoDownloadBody: "Turn on automatic downloads in global settings, or install the matching Java version.",
  pinnedMissing: "The selected Java is no longer on this computer",
  globalPinnedMissing: "The default Java set in Settings is no longer on this computer",
  fitLowerGlobalBody: "This instance uses the default Java set in Settings. Change the default Java back to automatic, or choose a Java for this instance above.",
  openJavaSettings: "Change default Java",
  useAuto: "Use automatic",
  javaError: "Couldn't read the Java installations on this computer",
  javaRequiredError: "Couldn't read which Java this version requires",

  jvmTitle: "JVM arguments",
  jvmSubtitle: `Added after ${APP_NAME_EN}'s default arguments; usually no changes needed`,
  unsaved: "Unsaved",
  jvmInput: "JVM arguments",
  jvmPlaceholder: "e.g. -XX:+UseG1GC -XX:MaxGCPauseMillis=50",
  needsJava: (major: number) => `Requires Java ${major}`,
  heapOverride: "-Xmx and -Xms here override the memory setting above",
  saveHint: "Ctrl + Enter to save",
  restore: "Discard changes",
  saveArgs: "Save arguments",
  jvmSaved: "JVM arguments saved",
  jvmSavedBody: "Takes effect at next launch",
  jvmCleared: `Cleared. ${APP_NAME_EN}'s default arguments will be used`,

  windowTitle: "Version isolation and window",
  isolation: "Version isolation",
  isolationFollow: "Use global",
  isolationOn: "On",
  isolationOff: "Off",
  isolationFollowNote: (policy: string, isolated: boolean) =>
    `Uses the global setting, “${policy}”. ${isolated ? "This instance keeps its own worlds and config files." : "This instance shares worlds and config files with other instances that aren't isolated."}`,
  isolationFollowForcedNote: (policy: string) => `Uses the global setting, “${policy}”. This instance's folder already contains worlds or mods, so its files are still kept separate.`,
  isolationOnNote: "Worlds, config files, and resource packs are stored in the instance's own folder.",
  isolationOffNote: "Shares the worlds and config files in .minecraft with other instances that aren't isolated.",
  isolationOffForcedNote: "This instance's folder already contains worlds or mods, so its files are still kept separate.",
  windowMode: "Game window",
  windowModeNote: "Window size and full screen at launch.",
  windowCustom: "Custom",
  windowFollowSize: "Global default window size",
  windowFollowUnspecified: "No global size set, using the game's default",
  windowFullscreen: "Full screen",
  windowFollowFullscreen: "Full screen is on in global settings",
  resolution: "Window resolution",
  resolutionNote: "Width 320–7680, height 240–4320.",
  resolutionWidth: "Window width",
  resolutionHeight: "Window height",
  pixels: "px",
  fullscreen: "Launch in full screen",
  fullscreenNote: "Goes straight to full screen when the game opens, ignoring the window size above.",

  manageTitle: "Manage instance",
  nameTitle: "Instance name",
  nameNote: "Shown in the sidebar, the Library, and the launch capsule. It's also the name of the instance folder.",
  rename: "Rename",
  pinTitle: "Pin to sidebar",
  pinNote: "Keeps the instance in the sidebar as an isometric block, so you can open it with one click.",
  folderTitle: "Instance folder",
  open: "Open",
  templateTitle: "Use as default settings for new instances",
  templateNote: "Saves a copy of this instance's options.txt (key binds, render distance, and more) and server list that new instances can start with.",
  templateUnknownSource: "The current default comes from files in the data folder",
  templateSource: (savedAt: number | null, now: number) => ({
    before: "Current default from “",
    after: savedAt === null ? "”" : `”, saved ${formatRelative(savedAt, now)}`,
  }),
  templateAbsent: "No default settings yet, so there are none to use for new instances.",
  templateDisabled: `Using default settings for new instances is off. You can turn it on in Settings > ${SETTINGS_SECTION_LABEL.game}.`,
  templateError: (message: string) => `Couldn't read the default settings: ${message}`,
  templateSave: "Save as default",
  templateClear: "Clear",
  repairTitle: "Download missing files",
  repairNote: "Checks the vanilla game files, libraries, and loader again, and downloads any that are missing or damaged. Worlds aren't affected.",
  repairRunning: "The game is running. Stop it before downloading missing files.",
  repair: "Download",
  repairing: "In progress",
  reinstallLoaderNote:
    "Runs the loader's installation again to restore files that only its installer can generate. The game version, loader version, mods, config files, and worlds stay the same.",
  reinstallLoaderRunning: "The game is running. Stop it before reinstalling the loader.",
  reinstallLoader: "Reinstall",
  deleteTitle: "Delete instance",
  deleteWorlds: (n: number) => `The instance will be moved to the Recycle Bin along with ${n} ${plural(n, "world", "worlds")}.`,
  deleteNoWorlds: "This instance has no worlds. The instance folder will be moved to the Recycle Bin.",
  deleteRunning: "The game is running. Stop it first.",
  deleteNoteRunning: (note: string) => `${note} The game is running. Stop it first.`,
  settingsError: "Couldn't read the instance settings",
} satisfies Copy<typeof zh.SETTINGS_COPY>;

export const JVM_PRESET_LABEL = {
  g1: "G1 collector",
  zgc: "Generational ZGC",
  pretouch: "Pre-touch memory",
  utf8: "UTF-8 encoding",
} satisfies Copy<typeof zh.JVM_PRESET_LABEL>;
