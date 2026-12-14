// 实例详情页文案的英文译表。各条的用处与取舍见简体中文源表 overview-copy.zh-CN.ts。

import { LOADER_NAME } from "../../copy/common";
import { SETTINGS_SECTION_LABEL } from "../../copy/common.en-US";
import { cluePointer } from "../../copy/crash";
import { sentence } from "../../copy/session";
import { formatBytes, formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./overview-copy.zh-CN";

/** 数量加名词：只有 1 用单数，0 也用复数。 */
const count = (n: number, one: string, other: string) => `${n} ${n === 1 ? one : other}`;

/** 列举：「A」「A and B」「A, B, and C」。 */
const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

export const PAGE_COPY = {
  tabsLabel: "Instance details",
  liveBadge: "Live",
  updatesBadge: (n) => count(n, "update", "updates"),
} satisfies Copy<typeof zh.PAGE_COPY>;

// ---------------------------------------------------------------- 头图

export const HERO_COPY = {
  eyebrowVanilla: "Vanilla instance",
  eyebrowModded: "Modded instance",
  eyebrowModpack: (source) => `Modpack · ${source}`,
  modpackLocal: "Local file",
  played: (minutes) => `Played for ${formatPlaytime(minutes)}`,
  playedUnknown: "Couldn't read playtime",
  rename: "Rename",
  renameInput: "Instance name",
  saveName: "Save name",
  cancelRename: "Cancel renaming",
  renamed: (name) => `Renamed to “${name}”`,
  versionUnknown: "Unknown version",
  broken: "Incomplete files",
  brokenUnreadable: "Couldn't read the version JSON",
  installing: (pct) => `Installing ${pct}`,
  updating: (pct) => `Updating ${pct}`,
  rollingBack: (pct) => `Rolling back ${pct}`,
  restoringConfig: (pct) => `Restoring config files ${pct}`,
  paused: (pct) => `Paused ${pct}`,
  installingQueued: "Waiting to install",
  backingUp: "Processing worlds…",
  moving: "Moving to another game directory…",
  cloning: "Duplicating…",
  upgrading: (pct) => `Upgrading ${pct}`,
  lastCrash: "Crashed last time",
  pin: "Pin to sidebar",
  unpin: "Unpin from sidebar",
  openFolder: "Open instance folder",
  exportModpack: "Export modpack",
  moveInstance: "Move to another game directory…",
  cloneInstance: "Duplicate instance…",
  upgradeInstance: "Upgrade game version…",
  revertUpgrade: "Roll back upgrade…",
  repair: "Download missing files",
  delete: "Delete instance",
} satisfies Copy<typeof zh.HERO_COPY>;

// ---------------------------------------------------------------- 锁定矩阵的原因

export const LOCK_REASON = {
  placeholderFolder: "Can't open the folder until this new instance finishes installing",
  work: {
    folder: {
      installing: "Can't open the folder while an installation is writing to it",
      renaming: "Can't open the folder while this instance is being renamed",
      deleting: "This instance is being deleted",
      moving: "Can't open the folder while this instance is being moved to another game directory",
      cloning: "Can't open the folder while this instance is being duplicated",
    },
    settings: {
      installing: "Can't change settings while an installation is writing to this instance's folder",
      renaming: "Can't change settings while this instance is being renamed",
      deleting: "This instance is being deleted",
      moving: "Can't change settings while this instance is being moved to another game directory",
      cloning: "Can't change settings while this instance is being duplicated",
    },
    checkUpdates: {
      installing: "Can't check for updates while an installation is writing to this instance's folder",
      renaming: "Can't check for updates while this instance is being renamed",
      deleting: "This instance is being deleted",
      moving: "Can't check for updates while this instance is being moved to another game directory",
      cloning: "Can't check for updates while this instance is being duplicated",
    },
    mods: {
      installing: "Can't change mods while an installation is writing to this instance's folder",
      renaming: "Can't change mods while this instance is being renamed",
      deleting: "This instance is being deleted",
      moving: "Can't change mods while this instance is being moved to another game directory",
      cloning: "Can't change mods while this instance is being duplicated",
    },
  },
  export: {
    placeholder: "Can't export until this new instance finishes installing",
    installing: "Can't export while an installation is writing to this instance's folder",
    renaming: "Can't export while this instance is being renamed",
    deleting: "This instance is being deleted",
    moving: "Can't export while this instance is being moved to another game directory",
    cloning: "Can't export while this instance is being duplicated",
    broken: "This instance has incomplete files. Repair it before exporting",
    savesInGame: "Worlds can change at any time while the game is running. They can be included after the game exits",
    savesBackingUp: "Can't include worlds while they're being processed",
  },
  move: {
    placeholder: "Can't move until this new instance finishes installing",
    broken: "This instance has incomplete files. Repair it before moving",
  },
  clone: {
    placeholder: "Can't duplicate until this new instance finishes installing",
    broken: "This instance has incomplete files. Repair it before duplicating",
  },
  upgrade: {
    placeholder: "Can't upgrade until this new instance finishes installing",
    broken: "This instance has incomplete files. Repair it before upgrading",
  },
  addLoader: {
    placeholder: "Can't install a loader until this new instance finishes installing",
    broken: "This instance has incomplete files. Repair it before installing a loader",
  },
  unrepairable: (reason) => `This instance has incomplete files that can't be repaired by downloading: ${reason}`,
} satisfies Copy<typeof zh.LOCK_REASON>;

// ---------------------------------------------------------------- 移到其他游戏目录

export const MOVE_COPY = {
  title: "Move to another game directory",
  subtitle: (name) => `“${name}” will be moved along with its world backups`,
  targetsLabel: "Target game directory",
  unavailable: "Can't access this location right now",
  noOthers: "No other game directories have been added yet. Choose a folder as the target.",
  pickFolder: "Choose another folder…",
  pickTitle: (name) => `Choose a target folder for “${name}”`,
  pickError: "Couldn't open the folder picker",
  pickedNew: "Will be added to the game directory list after the move",
  pickedCurrent: "Current game directory",
  checking: "Checking the target…",
  previewError: (reason) => `Couldn't check the target: ${reason}`,
  retry: "Retry",
  instance: "Instance",
  instanceValue: (bytes, files) => `${formatBytes(bytes)} · ${count(files, "file", "files")}`,
  backups: "World backups",
  backupsValue: (n, bytes) => (n === 0 ? "None" : `${count(n, "backup", "backups")} · ${formatBytes(bytes)}`),
  shared: "Shared files to add",
  sharedValue: (files, bytes) => (files === 0 ? "All already in the target" : `${count(files, "file", "files")} · ${formatBytes(bytes)}`),
  bases: "Versions also moved",
  reused: "Versions already in the target",
  versions: (ids) => ids.join(", "),
  write: "Needed on the target drive",
  free: "Free on the target drive",
  sameVolume: "Both game directories are on the same drive, so the instance and its world backups will be moved directly without taking up extra space.",
  crossVolume:
    "The target is on another drive. After the files are copied and verified, the originals will be permanently deleted, not moved to the Recycle Bin.",
  notIsolated: "Version isolation is off for this instance. Its worlds, mods, and game settings are at the root of the original game directory, where other instances share them, and won't be moved with the instance.",
  missingInSource: (n) =>
    `The original game directory is also missing ${count(n, "shared file", "shared files")}. ${n === 1 ? "It" : "They"} will be downloaded the first time this instance is launched after the move.`,
  pinned: "The instance will be unpinned from the sidebar after the move.",
  blockedTitle: "Can't move right now",
  renameAction: "Rename instance",
  cancel: "Cancel",
  confirm: "Move instance",
  needTarget: "Choose a target game directory",
  checkingReason: "Checking the target",
  previewFailedReason: "Couldn't check the target. Retry before moving",
  blockedReason: "Resolve the problems listed above first",
} satisfies Copy<typeof zh.MOVE_COPY>;

// ---------------------------------------------------------------- 导出整合包

export const EXPORT_COPY = {
  title: "Export modpack",
  subtitle: (name, mcVersion, loader) => {
    const head = mcVersion === null ? `“${name}”` : `“${name}” · ${mcVersion}`;
    return loader === null ? head : `${head} · ${loader}`;
  },
  reading: "Reading mods and config files…",
  readingReason: "Reading mods and config files",
  retry: "Retry",
  cancel: "Cancel",
  submit: "Export modpack",
  needName: "Enter a name",
  needVersion: "Enter a version number",
  nameLabel: "Name",
  versionLabel: "Version number",
  summaryLabel: "Summary",
  summaryPlaceholder: "Describe this modpack in one sentence",
  bundleTitle: "Also include",
  extra: {
    config: "Config files (config)",
    defaultconfigs: "Default config files (defaultconfigs)",
    kubejs: "KubeJS scripts (kubejs)",
    scripts: "CraftTweaker scripts (scripts)",
    datapacks: "Global data packs (datapacks)",
    resourcepacks: "Resource packs (resourcepacks)",
    shaderpacks: "Shader packs (shaderpacks)",
    tacz: "TaCZ gun packs (tacz)",
    options: "Game options (options.txt)",
    saves: "Worlds (saves)",
  },
  savesHint: "Only needed for map modpacks, and can be very large",
  missingFolder: "This folder doesn't exist in the instance",
  missingOptions: "options.txt doesn't exist in the instance",
  missingGunPacks: "The instance has no gun packs in .zip format",
  none: "None",
  fileStat: (files, bytes) => `${count(files, "file", "files")} · ${formatBytes(bytes)}`,
  disabledMods: (n) => `Include ${count(n, "disabled mod", "disabled mods")}`,
  disabledHint: "Still disabled after import",
  statsLabel: "Export preview",
  indexedLabel: "Linked to Modrinth",
  indexedValue: (n) => count(n, "mod", "mods"),
  indexedHint: "Downloaded from Modrinth on import",
  bundledLabel: "Bundled in the file",
  unlisted: (n) =>
    n === 1
      ? "1 mod isn't on Modrinth, so its file will be bundled directly in the modpack. Before sharing, make sure the author allows redistribution."
      : `${n} mods aren't on Modrinth, so their files will be bundled directly in the modpack. Before sharing, make sure the authors allow redistribution.`,
  showList: "Show",
  hideList: "Hide",
  unlistedListLabel: "Mods bundled directly",
  skipped: (n) => (n === 1 ? "1 file has a name that isn't safe on Windows and will be skipped" : `${n} files have names that aren't safe on Windows and will be skipped`),
} satisfies Copy<typeof zh.EXPORT_COPY>;

// ---------------------------------------------------------------- 概览

export const OVERVIEW_COPY = {
  brokenTitle: "Can't launch for now: this instance has incomplete files",
  unrepairableTitle: "This instance has incomplete files that can't be repaired by downloading",
  unrepairableBody: (reason) => sentence(reason),
  unreadableTitle: "Can't launch for now: the version JSON couldn't be read",
  unreadableBody: (reason, hint) => `${reason} ${hint}`,
  repair: "Repair instance",
  repairStarted: (name) => `Started downloading missing files for “${name}”`,
  repairStartedBody: "See Downloads for progress",
  reinstallLoaderStarted: (name) => `Started reinstalling the loader for “${name}”`,
  queuedTitle: "Installation queued",
  queuedBody: "Starts automatically when the tasks ahead of it finish",
  installProgressTail: (speed, total) => (total === null ? ` · ${speed}` : ` · ${speed} · ${total} in total`),
  installStepProgressTail: (step, speed) => ` · ${step} · ${speed}`,
  viewTasks: "View Downloads",
  failedTitle: (title) => `Last launch failed: ${title}`,
  crashTitle: (relative) => `Last launch crashed · ${relative}`,
  crashBody: (label) => `${cluePointer([label])}. The diagnosis has fixes you can try with one click.`,
  crashBodyNoClue: "No known cause found. Check the full log to track it down.",
  crashBodyPending: "Reading the crash report…",
  viewCrash: "View diagnosis",

  statPlaytime: "Playtime",
  statLastPlayed: "Last played",
  statMods: "Mods",
  statWorlds: "Worlds",
  hoursUnit: (minutes) => `hr ${minutes} min`,
  minutesUnit: "min",
  perWeek: (hours) => `Averages ${hours} hr a week`,
  notStarted: "Not played yet",
  underAMinute: "Played for less than a minute",
  never: "Never",
  rememberOnLaunch: "Recorded from the first launch",
  playUnknown: "Unavailable",
  playError: (reason) => `Couldn't read play history: ${reason}`,
  dirError: (reason) => `Couldn't read the instance folder: ${reason}`,
  // 标签已经写了在数什么，单位不重复名词，也就不分单复数
  modsUnit: "installed",
  modsVanilla: "Vanilla doesn't load mods",
  modsOutdated: (n) => `${count(n, "update", "updates")} available`,
  modsLatest: "All up to date",
  modsUnknown: "Couldn't read mods",
  worldsUnit: "saved",
  worldsSize: (bytes) => `${formatBytes(bytes)} in total`,
  worldsNone: "No worlds yet",

  worldsTitle: "Worlds",
  worldsSubtitle: (n, bytes) => `${count(n, "world", "worlds")} · ${formatBytes(bytes)}`,
  worldsEmptySubtitle: "Worlds created in the game will appear here",
  openSaves: "Open worlds folder",
  openWorld: (name) => `Open the folder containing “${name}”`,
  enterWorld: (name) => `Play “${name}”`,
  enterWorldBlocked: {
    unknownVersion: "The version info of this instance is incomplete",
    legacy: "Versions before 1.20 can't launch straight into a world",
    moving: "Can't launch while this instance is being moved to another game directory",
    cloning: "Can't launch while this instance is being duplicated",
    backingUp: "Can't launch while worlds are being processed",
    launching: "This instance is starting",
    running: "The game is running",
  },
  recent: "Last played",
  worldNeverPlayed: "Not played yet",
  mode: { survival: "Survival", creative: "Creative", adventure: "Adventure", spectator: "Spectator", hardcore: "Hardcore" },
  modeUnknown: "Unknown mode",
  worldUnreadable: "Couldn't read world info",
  expandWorlds: (n) => `Show ${n} more`,
  collapse: "Show less",
  worldsEmptyTitle: "No worlds yet",
  worldsEmptyBody: "Launch the game and create a world, and it will appear here.",
  worldsError: "Couldn't load the world list",
  retry: "Retry",

  infoTitle: "Instance info",
  settings: "Settings",
  kvVersion: "Game version",
  kvLoader: "Loader",
  kvJava: "Java",
  kvMemory: "Maximum memory",
  kvModpack: "Modpack",
  modpackNone: "None (custom instance)",
  kvCreated: "Created",
  createdUnknown: "Not recorded by the file system",
  javaAutoFound: (major) => `Automatic · Java ${major}`,
  javaAutoDownload: "Downloads at launch",
  javaAutoNoDownload: "Not installed · automatic downloads are off",
  javaPinned: (major) => `Java ${major}`,
  javaPinnedMissing: "The selected Java is no longer on this computer",
  javaGlobalPinned: (major) => `Default · Java ${major}`,
  javaGlobalMissing: "The default Java set in Settings is no longer on this computer",
  javaRequired: (major) => ` · needs ${major}`,
  memoryFollow: " · global setting",

  modsTitle: "Mods",
  modsPartial: (total, shown) => `${count(total, "mod", "mods")} · ${shown} shown here`,
  modsCount: (total) => count(total, "mod", "mods"),
  manage: "Manage",
  vanillaPeek: "Vanilla doesn't load mods. To use them, install a loader on this instance.",
  newInstance: "New instance",
  noModsPeek: "No mods installed yet.",
  findMods: "Find mods in Discover",
  outdatedHint: (names, total) => {
    const rest = total - names.length;
    return `${LIST.format(rest > 0 ? [...names, `${rest} more`] : names)} ${total === 1 ? "has an update" : "have updates"}`;
  },
  updateAll: "Update all",
  modDisabledSuffix: " · Disabled",
  modsError: "Couldn't read the mod list",

  packsTitle: "Resource and shader packs",
  findPacks: "Find resource and shader packs in Discover",
  noShader: "No shader pack enabled",
  shaderSub: "Shader pack · needs Iris or OptiFine",
  shaderVanilla: "Vanilla can't load shader packs",
  shaderHint: "Shader packs can be installed from Discover",
  shaderInstalled: (count) => (count === 1 ? "1 shader pack added, not enabled" : `${count} shader packs added, none enabled`),
  shaderActive: "Enabled",
  noResourcePack: "No resource packs added",
  vanillaTextures: "Using vanilla textures",
  packEnabled: "Resource pack · enabled",
  packInactive: "Resource pack · not enabled",
  packsFoot: (loader: LoaderKind, mc) => `Find packs for ${LOADER_NAME[loader]} ${mc} in Discover.`,
  packsError: "Couldn't read resource and shader packs",
} satisfies Copy<typeof zh.OVERVIEW_COPY>;

// ---------------------------------------------------------------- 存档备份

export const WORLD_BLOCKER_LABEL = {
  installing: "being installed",
  repairing: "being repaired",
  renaming: "being renamed",
  deleting: "being deleted",
  moving: "being moved to another game directory",
  cloning: "being duplicated",
  upgrading: "being upgraded to another game version",
  backing_up: "processing worlds",
  exporting: "being exported as a modpack",
} satisfies Copy<typeof zh.WORLD_BLOCKER_LABEL>;

export const WORLD_BACKUP_COPY = {
  rowMenu: (world) => `More actions for “${world}”`,
  backup: "Back up world",
  viewBackups: "View backups",
  export: "Export world",

  runningBackup: "Can't back up until the game exits. A backup will be made automatically when it does",
  runningBackupNoAuto: "Can't back up until the game exits",
  runningRestore: "Can't restore until the game exits",
  blocked: (instance, activity) => `“${instance}” is ${activity}. Try again when it finishes`,
  worldBusy: "This world is being processed",

  exportDialogTitle: (world) => `Export “${world}”`,
  exportFilter: "World archive (*.zip)",

  modalTitle: (world) => `Backups of “${world}”`,
  modalSubtitle: (n, bytes) => `${count(n, "backup", "backups")} · ${formatBytes(bytes)} in total`,
  modalSubtitleEmpty: "No backups yet",
  sharedSuffix: " · Shared by all instances that use the same worlds",
  kindLabel: { auto: "Auto", manual: "Manual" },
  dateTime: (date, time) => `${date} at ${time}`,
  moment: (absolute, relative) => `${absolute} · ${relative}`,
  formerName: (levelName) => `Named “${levelName}” at the time`,
  restore: "Restore",
  restoreLabel: (moment) => `Restore the backup from ${moment}`,
  remove: "Delete",
  removeLabel: (moment) => `Delete the backup from ${moment}`,
  autoOnNote: (keep) => `Worlds you've played are backed up automatically after the game exits. Each world keeps up to ${count(keep, "automatic backup", "automatic backups")}.`,
  autoOffNote: `Automatic backups are off. You can turn them on in Settings > ${SETTINGS_SECTION_LABEL.game}.`,
  autoSkippedNote: `${APP_NAME_EN} closes after the game starts, so worlds aren't backed up automatically. Change this in Settings > ${SETTINGS_SECTION_LABEL.general}.`,
  goSettings: "Open Settings",
  openFolder: "Open backup folder",
  noFolderYet: "No backups yet, so the backup folder hasn't been created",
  loadError: "Couldn't read the backup list",
  retry: "Retry",
  emptyTitle: "No backups yet",
  emptyBody: "Worlds you've played are backed up automatically when the game exits. You can also make a backup now.",
  emptyBodyManual: "You can make a backup now.",
} satisfies Copy<typeof zh.WORLD_BACKUP_COPY>;

export const WORLD_OPS_COPY = {
  importMenu: "Import worlds",
  importArchive: "From a .zip file",
  importFolder: "From a folder",
  copy: "Copy world",
  rename: "Rename",
  trash: "Move to Recycle Bin",
  runningManage: "Can't manage worlds until the game exits",

  importTitle: "Import worlds",
  importSource: (name) => `From ${name}`,
  importTarget: "Import to",
  scanning: "Looking for worlds…",
  importOne: (name, size) => `The world “${name}” (${size}) will be imported.`,
  importConfirm: "Import",
  numberedOnCollision: "A world folder with the same name already exists. A number will be added to the name of the imported world, and existing worlds won't be overwritten.",
  copyNumberedOnCollision: "The target instance already has a world folder with the same name. A number will be added to the name of the copy, and existing worlds won't be overwritten.",
  nonePicked: "Select at least one world",
  scanningReason: "Looking for worlds",
  scanFailedReason: "The selected file or folder can't be read",
  retry: "Retry",
  cancel: "Cancel",

  copyTitle: "Copy world",
  copySubtitle: (instance) => `From “${instance}”`,
  copyTarget: "Copy to",
  thisInstance: (instance) => `${instance} (this instance)`,
  copyConfirm: "Copy",
  copySameSavesNumbered: "A number will be added to the name of each copy, and the original worlds won't be overwritten.",
  sharedSaves: (target) => `Version isolation is off for both “${target}” and this instance, so they share one saves folder. The copies will appear in both instances.`,

  newerOne: (world, saved, version) => `“${world}” was last saved in ${saved}, and the target instance uses ${version}. Opening it in an older version may damage the world.`,
  newerSome: (count, version) => `${count} of the selected worlds were last saved in a version newer than ${version}. Opening them in an older version may damage the worlds.`,

  renameTitle: "Rename world",
  renameLabel: "World name",
  renameHint: "Only the name shown in the game changes. The world folder keeps its name.",
  renameConfirm: "Rename",
  nameEmpty: "Enter a world name",
  nameTooLong: (max) => `The world name can have up to ${max} characters`,
  nameControlChar: "The world name can't contain line breaks or other control characters",
} satisfies Copy<typeof zh.WORLD_OPS_COPY>;

export const DATA_PACK_COPY = {
  menu: "Data packs…",
  modalTitle: (world) => `Data packs in “${world}”`,
  modalSubtitle: (n, bytes) => `${count(n, "data pack", "data packs")} · ${formatBytes(bytes)} in total`,
  modalSubtitleEmpty: "No data packs yet",
  loadError: "Couldn't read the data packs",
  retry: "Retry",
  emptyTitle: "No data packs yet",
  emptyBody: "Install data packs from Discover, or add a .zip file from this computer.",
  unrecorded: "This world doesn't record which data packs are enabled yet, so they can't be enabled or disabled. Open the world in the game once first.",
  folderPack: "Folder",
  metaMissing: "pack.mcmeta is missing, so the game won't load this data pack",
  metaUnreadable: (reason) => `Couldn't parse pack.mcmeta, so the game won't load this data pack: ${reason}`,
  updateTo: (version) => `${version} available`,
  update: "Update",
  updateLabel: (name) => `Update ${name}`,
  toggleLabel: (name, enabled) => (enabled ? `Disable ${name}` : `Enable ${name}`),
  trashLabel: (name) => `Move ${name} to the Recycle Bin`,
  openFolder: "Open data pack folder",
  add: "Add data pack",
  checkUpdates: "Check for updates",
  noUpdates: "All data packs are up to date",
  running: "Can't change data packs while the game is running",
  added: (name) => `Added data pack ${name}`,
  trashed: (name) => `Moved ${name} to the Recycle Bin`,
  error: {
    add: "Couldn't add the data pack",
    trash: "Couldn't remove the data pack",
    toggle: "Couldn't change whether the data pack is enabled",
    check: "Couldn't check for data pack updates",
    update: "Couldn't update the data pack",
  },
} satisfies Copy<typeof zh.DATA_PACK_COPY>;
