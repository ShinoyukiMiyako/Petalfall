// 将游戏设置应用到其他实例的弹窗、完成通知与恢复确认框文案的英文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./share-settings-copy.zh-CN";

/** 更多操作菜单里恢复一项的名称。菜单项带省略号，备份说明引用时不带，两处共用以免改了一处漏了另一处。 */
const RESTORE_ITEM = "Restore previous game options";

export const SHARE_SETTINGS_COPY = {
  menu: "Apply game options to other instances…",
  title: "Apply game options to other instances",
  subtitle: (name) => `From “${name}”`,
  checking: "Reading game options…",
  previewError: (reason) => `Couldn't read the game options: ${reason}`,
  retry: "Retry",
  partsTitle: "Options to apply",
  part: {
    keys: "Key binds",
    video: "Video, interface, and other options",
    sound: "Sound",
    servers: "Server list",
  },
  partHint: {
    keys: "Key binds are stored differently before and after 1.13. Instances that store them differently won't get key binds",
    video: "Render distance, graphics, GUI scale, mouse, chat, and more. The resource pack list isn't applied",
    sound: "Volume for each category, output device, and subtitles",
    servers: "Only servers missing from the target are added. Servers already in the target are kept",
  },
  partMissing: "This instance's game options don't include this yet",
  serversMissing: "This instance's server list is empty",
  serversUnreadable: "Couldn't read this instance's server list",
  emptySource: "This instance has no game options yet. Start the game once, then apply them.",
  targetsTitle: "Target instances",
  noTargets: "There are no other instances to apply to.",
  sharedHidden: "Other instances without version isolation share game options with this instance, so they aren't listed.",
  sharedTargets: "Instances without version isolation share one set of game options. Applying to one of them changes all of them.",
  targetLabel: (name, reason) => (reason === null ? name : `${name}, ${reason}`),
  targetRunning: "Can't apply while the game is running",
  targetShared: (by) => `Can't apply while “${by}” is running. It shares game options with this instance`,
  keysDifferent: "Key binds are stored differently here and won't be applied",
  keysUnknown: "Couldn't tell how key binds are stored here, so they won't be applied",
  backupNote: `The original options.txt and server list of each target are backed up first. To restore them, choose “${RESTORE_ITEM}” from the “More actions” menu of that instance.`,
  cancel: "Cancel",
  confirm: "Apply",
  checkingReason: "Reading game options",
  previewFailedReason: "Couldn't read the game options. Retry, then apply",
  nonePartPicked: "Select what to apply",
  noneTargetPicked: "Select target instances",
  willOverwrite: (count) => (count === 1 ? "1 instance will be overwritten" : `${count} instances will be overwritten`),
  applyError: "Couldn't apply game options",

  appliedOne: (source, target) => `Applied the game options of “${source}” to “${target}”`,
  appliedMany: (source, count) => `Applied the game options of “${source}” to ${count} instances`,
  unchangedBody: (count) => (count === 1 ? "1 other instance already matched and wasn't changed" : `${count} other instances already matched and weren't changed`),
  allUnchanged: (source) => `The selected instances already match the game options of “${source}”`,
  undo: "Undo",
  undoError: "Couldn't restore the previous game options",
  undone: "Restored the previous game options",

  restoreMenu: `${RESTORE_ITEM}…`,
  restoreTitle: (name) => `Restore the game options of “${name}”?`,
  restoreBody: (moment, source) =>
    `options.txt and the server list will go back to how they were before the options of “${source}” were applied on ${moment}. Options changed in the game since then will be lost.`,
  restoreShared: "Version isolation is off for this instance. Other instances sharing these options are restored as well.",
  restoreConfirm: "Restore",
  restoreRunning: "Can't restore game options while the game is running",
  restoreSharedRunning: (by) => `Can't restore while “${by}” is running. It shares game options with this instance`,
  restoreError: "Couldn't restore game options",
  restored: (name) => `Restored the previous game options of “${name}”`,
  placeholder: "Can't apply game options until this new instance finishes installing",
  broken: "Instance files are incomplete. Repair the instance before applying game options",
} satisfies Copy<typeof zh.SHARE_SETTINGS_COPY>;
