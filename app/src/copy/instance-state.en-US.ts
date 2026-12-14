// 实例状态的文案（英文）。出处与用途的说明见 instance-state.zh-CN.ts。

import { formatBytes } from "../domain/format";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./instance-state.zh-CN";

export const INCOMPLETE_COPY = {
  markerUnreadable: ({ path, cause }) => `Couldn't read the record of the unfinished installation (${path}): ${cause}`,
  unknown: (message) =>
    message === null ? "The last installation or repair didn't finish, so some files are incomplete" : `The last installation or repair didn't finish: ${message}`,
  modpack: "The modpack import didn't finish. Delete this instance and import the modpack again",
  install: {
    pending: `The installation didn't finish: ${APP_NAME_EN} was closed partway through`,
    cancelled: "The installation was canceled, so some files are incomplete",
    failed: (message) => (message === null ? "The installation didn't finish" : `The installation didn't finish: ${message}`),
  },
  repair: {
    pending: `The repair didn't finish: ${APP_NAME_EN} was closed partway through`,
    cancelled: "The repair was canceled, so some files are still incomplete",
    failed: (message) => (message === null ? "The repair didn't finish" : `The repair didn't finish: ${message}`),
  },
} satisfies Copy<typeof zh.INCOMPLETE_COPY>;

export const BROKEN_COPY = {
  missingJson: "The version JSON is missing",
  parse: ({ cause }) => `The version JSON is damaged: ${cause}`,
  unreadable: ({ path, cause }) => `Couldn't read the version JSON (${path}): ${cause}`,
} satisfies Copy<typeof zh.BROKEN_COPY>;

export const UNREPAIRABLE_COPY = {
  noRecord: {
    missingJson: "The version JSON is missing, and there's no record of what was installed",
    parse: ({ cause }) => `The version JSON is damaged (${cause}), and there's no record of what was installed`,
  },
  withRename: (reason, name) => `${reason}. The folder contains a version file named ${name}.json. Rename the instance to ${name} to have it recognized`,
  unknownLoader: {
    marker: (loader) => `The record of the unfinished installation lists an unknown loader: ${loader}`,
    record: (loader) => `The installation record lists an unknown loader: ${loader}`,
  },
  modpack: "The modpack import didn't finish, and a repair can't restore the missing mods and config files. Delete this instance and import the modpack again",
} satisfies Copy<typeof zh.UNREPAIRABLE_COPY>;

export const REPAIR_REFUSED_COPY = {
  sentence: (id, reason) => `“${id}” can't be repaired: ${reason}.`,
  externalLoader: (loader) => `${loader} is installed. Only Fabric, Quilt, Forge, NeoForge, and OptiFine releases installed on their own can be reinstalled, so ${loader} would be lost`,
  noLoader: "No loader is installed, so there's nothing to reinstall",
  loaderVersion: (loader) => `Couldn't read the ${loader} version, so the same version can't be reinstalled`,
  gameVersion: "Couldn't read the game version, so the loader can't be reinstalled as it was",
} satisfies Copy<typeof zh.REPAIR_REFUSED_COPY>;

export const CURRENT_UNKNOWN_COPY = {
  loaderVersion: (loader) => `Couldn't read the ${loader} version`,
  gameVersion: "Couldn't identify the game version",
} satisfies Copy<typeof zh.CURRENT_UNKNOWN_COPY>;

export const DELETE_INSTANCE_COPY = {
  title: (name) => `Delete “${name}”?`,
  worldsLead: "The instance folder will be moved to the Recycle Bin, along with its ",
  worldsCount: (n) => (n === 1 ? "1 world" : `${n} worlds`),
  worldsTail: (bytes) => ` (${formatBytes(bytes)}):`,
  backupHint: "To keep your worlds, first choose “Back up world” from the world menu on the Overview tab.",
  backupsKeptLead: (count) => (count === 1 ? "1 world backup is kept in " : `${count} world backups are kept in `),
  backupsKeptTail: ". Backups aren't deleted with the instance. You can restore them later from another instance with “Restore from backup” on its Worlds card.",
  backupsLeftLead: (count) => (count === 1 ? "1 backup of its former worlds is kept in " : `${count} backups of its former worlds are kept in `),
  noWorlds: "This instance has no worlds. The instance folder, its mods, and its config files will be moved to the Recycle Bin.",
  pendingTask: "The installation in progress will be canceled first.",
  confirmLabel: (worlds) => (worlds === 0 ? "Delete instance" : `Delete instance and ${worlds === 1 ? "1 world" : `${worlds} worlds`}`),
  previewLoading: "Checking which worlds will be deleted…",
  previewFailed: (reason) => `The instance can't be deleted right now, because the worlds that would be deleted with it couldn't be checked: ${reason}`,
  close: "Close",
} satisfies Copy<typeof zh.DELETE_INSTANCE_COPY>;

const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

export const DELETE_BLOCKED_COPY = {
  title: (name) => `Can't delete “${name}”`,
  body: (named, total) => {
    const names = named.map((name) => `“${name}”`);
    const others = total - named.length;
    if (others > 0) return `${LIST.format([...names, others === 1 ? "1 other instance" : `${others} other instances`])} depend on it. Delete those instances first`;
    return total === 1 ? `${names[0]} depends on it. Delete that instance first` : `${LIST.format(names)} depend on it. Delete those instances first`;
  },
  sentence: (title, body) => `${title}: ${body}.`,
} satisfies Copy<typeof zh.DELETE_BLOCKED_COPY>;

export const MODPACK_REIMPORT_COPY = {
  reimport: "Import again",
  menuReimport: "Import modpack again",
  delete: "Delete",
  deleteInstance: "Delete instance",
  note: "The modpack import didn't finish, and a repair can't restore the missing mods and config files. Delete this instance and import the modpack again.",
} satisfies Copy<typeof zh.MODPACK_REIMPORT_COPY>;

export const REPAIR_EXIT_COPY = {
  rescan: "Rescan",
  rename: (name) => `Rename to “${name}”`,
  unreadableHint: "Close any program that's using the file or fix its read permissions, then rescan to recover the instance.",
  unreadablePendingHint: "Close any program that's using the file or fix its read permissions, then rescan. After that, the instance still needs to be repaired once more.",
} satisfies Copy<typeof zh.REPAIR_EXIT_COPY>;

export const INSTANCE_IN_USE_COPY = {
  reason: (user) => `“${user}” is using this instance`,
  rename: (user) => `Can't rename while “${user}” is using this instance`,
  repair: (user) => `Can't repair while “${user}” is using this instance`,
  reinstallLoader: (user) => `Can't reinstall the loader while “${user}” is using this instance`,
  delete: (user) => `Can't delete while “${user}” is using this instance`,
  launch: (user) => `Can't launch while “${user}” is using this instance`,
  move: (user) => `Can't move while “${user}” is using this instance`,
  modpackUpdate: (user) => `Can't update the modpack while “${user}” is using this instance`,
  upgrade: (user) => `Can't upgrade while “${user}” is using this instance`,
  addLoader: (user) => `Can't install a loader while “${user}” is using this instance`,
} satisfies Copy<typeof zh.INSTANCE_IN_USE_COPY>;

/** 接在 is 之后。 */
export const BASE_ACTIVITY_LABEL = {
  installing: "being installed",
  repairing: "being repaired",
  renaming: "being renamed",
  deleting: "being deleted",
  launching: "starting",
  running: "running",
  moving: "being moved to another game directory",
  upgrading: "being upgraded",
} satisfies Copy<typeof zh.BASE_ACTIVITY_LABEL>;

export const BASE_BUSY_COPY = {
  repair: (base, activity) => `Can't repair while “${base}”, which this instance depends on, is ${activity}`,
  reinstallLoader: (base, activity) => `Can't reinstall the loader while “${base}”, which this instance depends on, is ${activity}`,
  move: (base, activity) => `Can't move while “${base}”, which this instance depends on, is ${activity}`,
  modpackUpdate: (base, activity) => `Can't update the modpack while “${base}”, which this instance depends on, is ${activity}`,
} satisfies Copy<typeof zh.BASE_BUSY_COPY>;

export const INSTANCE_LOCK_REASON = {
  running: "The game is running. Stop it first",
  runningMods: "Mod files are in use while the game is running",
  installing: "This instance is downloading missing files",
  renameRunning: "Can't rename while the game is running",
  renameInstalling: "An installation is writing to this instance's folder",
  moveRunning: "Can't move while the game is running",
  moveInstalling: "Can't move while an installation is writing to this instance's folder",
  cloneRunning: "Can't duplicate while the game is running",
  cloneInstalling: "Can't duplicate while an installation is writing to this instance's folder",
  upgradeRunning: "Can't upgrade while the game is running",
  upgradeInstalling: "Can't upgrade while an installation is writing to this instance's folder",
  addLoaderRunning: "Can't install a loader while the game is running",
  addLoaderInstalling: "Can't install a loader while an installation is writing to this instance's folder",
  repairInProgress: "In progress",
  modifying: {
    rename: "Can't rename while this instance's mods, resources, or settings are being changed",
    repair: "Can't repair while this instance's mods, resources, or settings are being changed",
    reinstallLoader: "Can't reinstall the loader while this instance's mods, resources, or settings are being changed",
    delete: "Can't delete while this instance's mods, resources, or settings are being changed",
    move: "Can't move while this instance's mods, resources, or settings are being changed",
    modpackUpdate: "Can't update the modpack while this instance's mods, resources, or settings are being changed",
    clone: "Can't duplicate while this instance's mods, resources, or settings are being changed",
    upgrade: "Can't upgrade while this instance's mods, resources, or settings are being changed",
    addLoader: "Can't install a loader while this instance's mods, resources, or settings are being changed",
  },
  backingUp: {
    rename: "Can't rename while this instance's worlds are being backed up or restored",
    repair: "Can't repair while this instance's worlds are being backed up or restored",
    reinstallLoader: "Can't reinstall the loader while this instance's worlds are being backed up or restored",
    delete: "Can't delete while this instance's worlds are being backed up or restored",
    move: "Can't move while this instance's worlds are being backed up or restored",
    modpackUpdate: "Can't update the modpack while this instance's worlds are being backed up or restored",
    clone: "Can't duplicate while this instance's worlds are being backed up or restored",
    upgrade: "Can't upgrade while this instance's worlds are being backed up or restored",
    addLoader: "Can't install a loader while this instance's worlds are being backed up or restored",
  },
  moving: {
    mods: "Can't change mods while this instance is being moved to another game directory",
    rename: "Can't rename while this instance is being moved to another game directory",
    repair: "Can't repair while this instance is being moved to another game directory",
    reinstallLoader: "Can't reinstall the loader while this instance is being moved to another game directory",
    delete: "Can't delete while this instance is being moved to another game directory",
    move: "This instance is being moved to another game directory",
    modpackUpdate: "Can't update the modpack while this instance is being moved to another game directory",
    clone: "Can't duplicate while this instance is being moved to another game directory",
    upgrade: "Can't upgrade while this instance is being moved to another game directory",
    addLoader: "Can't install a loader while this instance is being moved to another game directory",
  },
  cloning: {
    mods: "Can't change mods while this instance is being duplicated",
    rename: "Can't rename while this instance is being duplicated",
    repair: "Can't repair while this instance is being duplicated",
    reinstallLoader: "Can't reinstall the loader while this instance is being duplicated",
    delete: "Can't delete while this instance is being duplicated",
    move: "Can't move while this instance is being duplicated",
    modpackUpdate: "Can't update the modpack while this instance is being duplicated",
    upgrade: "Can't upgrade while this instance is being duplicated",
    addLoader: "Can't install a loader while this instance is being duplicated",
  },
} satisfies Copy<typeof zh.INSTANCE_LOCK_REASON>;

export const MODPACK_FALLBACK_NAME: Copy<typeof zh.MODPACK_FALLBACK_NAME> = "Modpack";
