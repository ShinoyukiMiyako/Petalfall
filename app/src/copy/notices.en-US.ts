// 通知、动作失败的标题与确认对话框文案的英文译表。

import type { AssetEffect } from "../ipc/launch";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./notices.zh-CN";

const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });
const ASSET_EFFECT: Readonly<Record<AssetEffect, string>> = { glyphs: "Chinese text shown as boxes", language: "an English interface", sound: "no sound" };

const mods = (count: number) => (count === 1 ? "1 mod" : `${count} mods`);
const packs = (count: number) => (count === 1 ? "1 pack" : `${count} packs`);
const files = (count: number) => (count === 1 ? "1 file" : `${count} files`);
const instances = (count: number) => (count === 1 ? "1 instance" : `${count} instances`);

const interrupted = (count: number, noun: string) =>
  count === 1
    ? `1 ${noun} hasn't finished and will be interrupted if you close now. You can retry it the next time you open ${APP_NAME_EN}.`
    : `${count} ${noun}s haven't finished and will be interrupted if you close now. You can retry them the next time you open ${APP_NAME_EN}.`;

// ---------------------------------------------------------------- 通知目录

export const TOAST_COPY = {
  crashed: (name: string) => `“${name}” crashed`,
  launchFailed: (name: string) => `Couldn't launch “${name}”`,
  stopFailed: "Couldn't stop the game process",
  modRemoved: (name: string) => `Removed ${name}`,
  modsEnabled: (count: number) => `Enabled ${mods(count)}`,
  modsDisabled: (count: number) => ({ title: `Disabled ${mods(count)}`, body: count === 1 ? "Added .disabled to the end of the file name" : "Added .disabled to the end of the file names" }),
  modsEnableFailed: (count: number) => `Couldn't enable ${mods(count)}`,
  modsDisableFailed: (count: number) => `Couldn't disable ${mods(count)}`,
  modAdded: (fileName: string) => `Added ${fileName}`,
  modsAdded: (count: number) => `Added ${mods(count)}`,
  modsAddFailed: (added: number, failed: number) => (added === 0 ? `Couldn't add ${mods(failed)}` : `Added ${mods(added)}, ${failed} couldn't be added`),
  modsRemoved: (count: number) => `Removed ${mods(count)}`,
  modsRemoveFailed: (count: number) => `Couldn't remove ${mods(count)}`,
  packRemoved: (name: string) => `Removed ${name}`,
  packAdded: (fileName: string) => `Added ${fileName}`,
  packsAdded: (count: number) => `Added ${packs(count)}`,
  packsAddFailed: (added: number, failed: number) => (added === 0 ? `Couldn't add ${files(failed)}` : `Added ${packs(added)}, ${failed} couldn't be added`),
  mixedReasons: "They failed for different reasons",
  updateIgnored: (name: string) => ({ title: `Ignoring updates for ${name}`, body: "Update checks will skip this mod. You can resume them from its “More actions” menu" }),
  updateRestored: (name: string) => `Resumed update checks for ${name}`,
  versionLocked: (name: string) => ({
    title: `Locked the version of ${name}`,
    body: "Update checks will skip this mod. You can unlock it from its “More actions” menu. It will still be replaced when the game version is upgraded or the modpack is updated",
  }),
  modsLocked: (count: number) => ({ title: `Locked the version of ${mods(count)}`, body: "Locked mods will still be replaced when the game version is upgraded or the modpack is updated" }),
  modsUnlocked: (count: number) => `Unlocked ${mods(count)}`,
  modsLockFailed: (count: number) => `Couldn't lock ${mods(count)}`,
  modsUnlockFailed: (count: number) => `Couldn't unlock ${mods(count)}`,
  rolledBack: (name: string, from: string, to: string) => ({ title: `Rolled back ${name}`, body: `${to} → ${from}` }),
  cannotRollback: "This change can't be rolled back",
  instanceDeleted: (name: string, worlds: number) =>
    worlds > 0 ? { title: `Deleted “${name}”`, body: worlds === 1 ? "1 world was moved to the Recycle Bin" : `${worlds} worlds were moved to the Recycle Bin` } : { title: `Deleted “${name}”` },
  playRecordsLagging: (name: string) => ({ title: `Couldn't update the play history of “${name}”`, body: "It will be brought up to date automatically later" }),
  accountDeleted: (name: string) => `Deleted account ${name}`,
  accountSwitched: (name: string) => `Switched to ${name}`,
  instanceSelected: (name: string) => ({ title: `“${name}” is now the current instance`, body: "It will appear under “Continue playing” on Home" }),
  settingChanged: (name: string, item: string, value: string) => ({ title: `${item} for “${name}” changed to ${value}`, body: "Takes effect at next launch" }),
  networkRestored: (failed: number) => (failed === 0 ? { title: "Back online" } : { title: "Back online", body: failed === 1 ? "1 download failed" : `${failed} downloads failed` }),
  retryAllAction: "Retry all",
  copyFailed: "Couldn't copy",
  pinLimit: "The sidebar fits up to 5 instances. Unpin one first",
  loggedIn: (name: string) => `Signed in as ${name}`,
  offlineAdded: (name: string) => `Added offline account ${name}`,
  authlibAdded: (name: string, server: string) => ({ title: `Added ${name}`, body: `authlib-injector · ${server}` }),
  continuingLaunch: (instance: string) => `Launching “${instance}”…`,
  templateSaved: (instance: string) => ({ title: `Saved the settings of “${instance}” as default settings`, body: "You can reuse them in the “Review” step when creating an instance" }),
  templateCleared: "Cleared the default settings",
  offlineLaunched: (name: string) => ({ title: `Launched “${name}” offline`, body: "This session is singleplayer only. Multiplayer servers and Realms aren't available" }),
  assetsMissingInGame: (name, effects) => ({
    title: `Some asset files for “${name}” weren't downloaded`,
    body: `This session may have ${LIST.format(effects.map((effect) => ASSET_EFFECT[effect]))}. Missing files will be downloaded again before the next launch`,
  }),
  screenshotsNotShared: (name) => ({ title: `“${name}” can't use the shared screenshots folder`, body: "Screenshots are still saved in the instance's own folder. See the launch log for the reason" }),
  viewCrashAction: "View diagnosis",
  autoBackupFailed: (instance: string, message: string) => ({ title: `Automatic backup of “${instance}” didn't finish`, body: message }),
  backupsNotMoved: (name: string, path: string) => ({ title: `World backups for “${name}” weren't renamed along with it`, body: `The backups are still in ${path}` }),
  backupDeleted: { title: "Deleted 1 backup", body: "Moved to the Recycle Bin" },
  worldTrashed: (world: string) => ({ title: `Moved “${world}” to the Recycle Bin` }),
  gameReattached: (name: string) => `Reconnected to “${name}”, which is still running`,
  brokenGameRecord: (path: string, movedTo: string | null) => ({
    title: "Couldn't read the record of the last running game",
    // 通知正文只显示三行，路径常占掉两行：后果写在前面
    body: `Playtime and crash diagnosis for that session won't be recorded. ${movedTo === null ? `The record couldn't be moved and is still at ${path}` : `The record was moved to ${movedTo}`}`,
  }),
  copyErrorAction: "Copy error details",
  openFolderAction: "Open folder",
} satisfies Copy<typeof zh.TOAST_COPY>;

export const ACTION_ERROR = {
  discardExportLeftovers: "Couldn't clean up files from the last unfinished export",
  launch: (name: string) => `Couldn't launch “${name}”`,
  stop: "Couldn't stop the game process",
  selectAccount: "Couldn't switch accounts",
  removeAccount: "Couldn't delete the account",
  refreshAccount: "Couldn't refresh the account",
  addOffline: "Couldn't add the offline account",
  microsoftLogin: "Couldn't start Microsoft sign-in",
  authlib: "Couldn't finish the authlib-injector sign-in",
  createInstance: "Couldn't start creating the instance",
  importModpack: "Couldn't start importing the modpack",
  exportModpack: "Couldn't start exporting the modpack",
  moveInstance: "Couldn't start moving the instance",
  cloneInstance: "Couldn't duplicate the instance",
  upgradeInstance: "Couldn't start the upgrade",
  addLoader: "Couldn't start installing the loader",
  revertUpgrade: "Couldn't roll back the upgrade",
  revealExport: "Couldn't open the folder with the exported file",
  repair: "Couldn't start downloading missing files",
  reinstallLoader: "Couldn't start reinstalling the loader",
  deleteInstance: (name: string) => `Couldn't delete “${name}”`,
  renameInstance: "Couldn't rename the instance",
  instanceSettings: "Couldn't save the instance settings",
  importCoverImage: "Couldn't use the image on the instance card",
  settings: "Couldn't save the settings",
  gameDirectory: "Couldn't switch the game directory",
  pin: "Couldn't save the sidebar pins",
  selectInstance: "Couldn't set the current instance",
  toggleMod: "Couldn't enable or disable the mod",
  addMod: "Couldn't add the mod",
  removeMod: "Couldn't remove the mod",
  addPack: "Couldn't add the pack",
  removePack: "Couldn't remove the pack",
  togglePack: "Couldn't enable or disable the resource pack",
  reorderPack: "Couldn't save the resource pack order",
  selectShader: "Couldn't change the shader pack",
  checkPackUpdates: "Couldn't check for resource pack and shader pack updates",
  updateMods: "Couldn't check for mod updates",
  updateHold: "Couldn't save the update check setting",
  switchModVersion: "Couldn't change the mod version",
  install: "Couldn't add to the download queue",
  updateModpack: "Couldn't start updating the modpack",
  adoptModpack: "Couldn't start switching to the modpack's config files",
  probeNetwork: "Couldn't check the network connection",
  rollback: "Couldn't roll back",
  saveTemplate: "Couldn't save the default settings",
  clearTemplate: "Couldn't clear the default settings",
  cancelTask: "Couldn't cancel the task",
  pauseTask: "Couldn't pause the task",
  resumeTask: "Couldn't resume the task",
  openFolder: "Couldn't open the folder",
  backupWorld: "Couldn't start backing up the world",
  restoreWorld: "Couldn't start restoring the world",
  exportWorld: "Couldn't start exporting the world",
  deleteWorldBackup: "Couldn't delete this backup",
  findWorlds: "Couldn't read the worlds",
  importWorlds: "Couldn't start importing worlds",
  copyWorlds: "Couldn't start copying worlds",
  switchIsolation: "Couldn't start changing version isolation",
  renameWorld: "Couldn't rename the world",
  trashWorld: "Couldn't move the world to the Recycle Bin",
  installJava: "Couldn't start downloading Java",
  updateJava: "Couldn't start updating Java",
  dedicatedGpu: "Couldn't switch to the dedicated graphics card",
  graphicsApi: "Couldn't change the graphics API",
  servers: "Couldn't save the server list",
  firstRun: "Couldn't save the first-time setup",
  saveJournal: "Couldn't save the download records",
  loadCrash: "Couldn't read the crash report",
  recoverGame: "Couldn't reconnect to the game that's still running",
  backfillSessionLog: "Couldn't read this session's log from before reconnecting",
  refreshInstances: "Couldn't refresh the instance list",
  refreshAccounts: "Couldn't refresh the account list",
  artStatus: "Couldn't read the status of the vanilla textures",
  cancelLogin: "Couldn't cancel Microsoft sign-in",
  relogin: "Couldn't sign in again",
  readInstanceSettings: "Couldn't read the instance settings",
  subscribe: "Couldn't subscribe to backend events",
  // 通知标题只显示两行，任务标题放在最后，截断时丢的是它
  landTask: (title: string) => `Done, but follow-up settings weren't saved: ${title}`,
} satisfies Copy<typeof zh.ACTION_ERROR>;

export const FOREIGN_ACTION_ERROR = {
  scan: "Couldn't look for instances from other launchers",
  importInstance: "Couldn't start importing the instance",
  readSettings: "Couldn't read the version settings",
  applySettings: "Couldn't write the version settings",
} satisfies Copy<typeof zh.FOREIGN_ACTION_ERROR>;

export const GAME_DIR_SWITCH_COPY = {
  busyReason: "A game is running, or a task is using the current game directory. You can switch once that finishes",
  unavailableReason: "This location can't be accessed, so you can't switch to it",
  bangError: "The path can't contain “!”, or Java won't be able to read the game files there",
  confirmTitle: (name: string) => `Switch to “${name}”?`,
  confirmBody: "The Library will switch to the instances in this directory. Files in the original directory won't be moved or deleted.",
  confirmLabel: "Switch",
  emptyTitle: "No instances in this directory yet",
  emptyBody: (name: string, versions: number) => `“${name}” has ${versions === 1 ? "1 version" : `${versions} versions`}. Switching won't move any files.`,
  emptyAction: (name: string) => `Switch to ${name}`,
} satisfies Copy<typeof zh.GAME_DIR_SWITCH_COPY>;

export const BOOT_SLICE_ERROR = {
  settings: "Couldn't load the settings",
  accounts: "Couldn't load the account list",
  instances: "Couldn't load the instance list",
  pins: "Couldn't load the sidebar pins",
  tasks: "Couldn't load the download records",
  firstRun: "Couldn't load the first-time setup status",
} satisfies Copy<typeof zh.BOOT_SLICE_ERROR>;

// ---------------------------------------------------------------- 确认对话框

/** 放进双引号里的文字：任务标题自己带双引号时，内层换成单引号。 */
function quoted(text: string): string {
  return `“${text.replaceAll("“", "‘").replaceAll("”", "’")}”`;
}

export const CONFIRM_COPY = {
  cancel: "Cancel",
  keepDownloading: "Keep downloading",
  keepTasks: "Don't cancel",
  stopGame: (name: string) => ({
    title: "Stop the game?",
    body: `The “${name}” game process will be ended immediately, and unsaved progress may be lost. To exit normally, save and quit from the game menu.`,
    confirmLabel: "Stop game",
  }),
  cancelCreate: (taskTitle: string, instance: string) => ({
    title: `Cancel ${quoted(taskTitle)}?`,
    body: `“${instance}” isn't fully installed yet. If you cancel, this instance will be deleted.`,
    confirmLabel: "Cancel task",
  }),
  cancelImport: (taskTitle: string, instance: string) => ({
    title: `Cancel ${quoted(taskTitle)}?`,
    body: `“${instance}” isn't fully installed yet. If you cancel, this instance will be deleted. Downloaded files are kept for 7 days, so installing this modpack again within that time won't download them again.`,
    confirmLabel: "Cancel task",
  }),
  cancelRepair: (taskTitle: string, instance: string) => ({
    title: `Cancel ${quoted(taskTitle)}?`,
    body: `Files in “${instance}” will stay incomplete. You can choose “Repair instance” again later.`,
    confirmLabel: "Cancel task",
  }),
  cancelModpackUpdate: (taskTitle: string, instance: string) => ({
    title: `Cancel ${quoted(taskTitle)}?`,
    body: `If you cancel before files start being replaced, “${instance}” will stay as it is. Once replacement starts, it will run to completion.`,
    confirmLabel: "Cancel task",
  }),
  cancelAll: (count: number, body: string) => ({ title: count === 1 ? "Cancel 1 task?" : `Cancel all ${count} tasks?`, body, confirmLabel: "Cancel all" }),
  cancelAllBody: {
    creating: (creating: number) => `${instances(creating)} being created will be deleted.`,
    repairing: (repairing: number) => `${instances(repairing)} being repaired will be left with incomplete files.`,
    creatingAndRepairing: (creating: number, repairing: number) => `${instances(creating)} being created will be deleted, and ${instances(repairing)} being repaired will be left with incomplete files.`,
    downloads: "Anything downloaded so far will be discarded.",
    unfinished: "Any unfinished work will be discarded.",
  },
  restoreWorld: (world: string, moment: string) => ({
    title: `Restore the backup of “${world}”?`,
    body: `The world will go back to the state it was in when it was backed up (${moment}). The current world will be moved to the Recycle Bin, and you can restore it from there if needed.`,
    confirmLabel: "Restore backup",
  }),
  trashWorld: (world: string) => ({
    title: `Move “${world}” to the Recycle Bin?`,
    body: "You can restore it from the Recycle Bin if needed. Its backups will be kept.",
    confirmLabel: "Move to Recycle Bin",
  }),
  sameAccount: (next: string, other: string, account: string) => ({
    title: `Launch “${next}” with the same account?`,
    body: `“${other}” is using the account ${account}. If both games join the same server, the one that joins later will disconnect the one already there. Don't let both games join servers at the same time. The online status your friends see comes from whichever game joined last.`,
    confirmLabel: "Launch",
  }),
  closeWithOneSession: `The game will keep running. Reopen ${APP_NAME_EN} before the game ends to reconnect to it. Otherwise, playtime and crash diagnosis for this session won't be recorded.`,
  closeWithSessions: (count: number) => `${count} games will keep running. Reopen ${APP_NAME_EN} before they end to reconnect to them. Otherwise, their playtime and crash diagnosis won't be recorded.`,
  closeWithDownloads: (count: number) => interrupted(count, "download"),
  closeWithTasks: (count: number) => interrupted(count, "task"),
  closeWithPaused: (count: number) =>
    count === 1 ? "1 of them is paused, and won't stay paused after closing." : `${count} of them are paused, and won't stay paused after closing.`,
  closeAllPaused: (count: number) =>
    count === 1 ? "It's paused, and won't stay paused after closing." : "They're all paused, and won't stay paused after closing.",
  closeWithBackups: (count: number) =>
    count === 1
      ? "1 instance is backing up its worlds automatically. If you close now, this backup won't finish."
      : `${count} instances are backing up their worlds automatically. If you close now, these backups won't finish.`,
  closeBody: (sentences: readonly string[]) => sentences.join(" "),
  closeTitle: `Close ${APP_NAME_EN}?`,
  closeConfirm: `Close ${APP_NAME_EN}`,
} satisfies Copy<typeof zh.CONFIRM_COPY>;
