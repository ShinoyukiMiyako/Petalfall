// 整合包卡与就地更新文案的英文译表，与 copy.zh-CN.ts 同形；各条在哪里用见那一份。
// 整合包未经任何审核，译文同样不写 verified、approved、safe 这类说法。

import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import type { Platform } from "../../../domain/types";
import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);

/** 更新前与回滚前说同一句。 */
const olderMods = (n: number) =>
  `${n === 1 ? "1 mod will change to an older version" : `${n} mods will change to older versions`}. This may damage worlds, and you may not be able to join servers.`;

const TAKEN_DOWN_BODY = "The author may have deleted it, or the platform may have removed it because it contains malicious code.";

export const MODPACK_CARD_COPY = {
  title: "Modpack",
  source: (platform: string, name: string) => `${platform} · ${name}`,
  kvSource: "Source",
  kvPack: "Name and version",
  openFailed: "Couldn't open the modpack's page on the platform",
  kvVersion: "Current version",
  kvFollow: "Updates",
  followLabel: "Modpack updates",
  follow: { none: "Off", prompt: "Notify", auto: "Automatic" },
  followHint: { none: "Doesn't check for new versions of this modpack", prompt: "Checks for new versions when the instance is opened, and leaves updating to you" },
  kvBackups: "Backups from updates",
  backups: (size: string, versions: number) => `${size} · ${versions === 1 ? "1 old version" : `${versions} old versions`}`,
  backupsNone: "No backups yet",
  clearBackups: "Clear backups",
  kvUpdate: "Updates",
  checking: "Checking for updates…",
  upToDate: "Up to date",
  available: (version: string) => `Update available: ${version}`,
  // 实例库卡片的角标旁边还要放加载器标签，写得比上一条短
  newerTag: "New version",
  checkOff: "Update checks are off",
  checkedAt: (when: string) => `Last checked: ${when}`,
  notCheckedLocal: "Imported from a local file, so updates aren't checked",
  checkUpdates: "Check for updates",
  retry: "Retry",
  versionLabel: "Target version",
  groupOtherLine: "Other game versions or loaders",
  optionCurrent: "Current version",
  updateTo: (version: string) => `Update to ${version}`,
  switchTo: (version: string) => `Switch to ${version}`,
  sameVersion: "Already on this version",
  rollback: "Go back to the previous version",
  rollbackTo: (version: string) => `Go back to ${version}`,
  history: "Update history",
  otherLine: (games: readonly string[], loader: string | null) => {
    const versions = games.join(", ");
    if (loader === null) return `This modpack also has a version for ${versions}`;
    return games.length === 0 ? `This modpack also has a version for ${loader}` : `This modpack also has a version for ${versions} with ${loader}`;
  },
  takenDownBody: TAKEN_DOWN_BODY,
  takenDownLaunched:
    "If the game has been launched with this version, please change your Microsoft account password and sign out on all devices, check the other accounts you use, and scan this computer with antivirus software.",
  openAccountPage: "Open Microsoft account page",
  contentChangedTitle: "The current version was changed after release",
  unfinishedTitle: { update: "The modpack update didn't finish", rollback: "The modpack rollback didn't finish", unknown: "The modpack update didn't finish" },
  unfinishedBody: (from: string, to: string) => `It was interrupted (${from} → ${to}). Continue it, or revert to the version before the interruption.`,
  resume: "Continue",
  revert: "Revert",
  pendingLock: "The last modpack operation didn't finish. First continue it, or revert to the version before the interruption",
  pausedTitle: "Updates paused",
  resumeFollow: "Resume updates",
  pausedReason: {
    rollback: "Went back to the previous version",
    downgrade: "Switched to an earlier version",
    team_changed: "The modpack's author team has changed",
    unknown: "Unknown reason",
  },
  notIsolated: "Version isolation is off for this instance, so the modpack can't be updated in place. Turn on version isolation in the instance settings.",
  openSettings: "Open settings",
  clearTitle: "Clear modpack backups?",
  clearBody: (size: string) =>
    `Old version files kept by updates and files replaced during updates will be deleted, ${size} in total. After that, you won't be able to go back to the previous version, and the replaced files can't be recovered.`,
  clearConfirm: "Clear",
  actionError: {
    follow: "Couldn't save the modpack update setting",
    resumeFollow: "Couldn't resume updates",
    clearBackups: "Couldn't clear the modpack backups",
    finish: "Couldn't resolve the interrupted modpack operation",
    openAccountPage: "Couldn't open the Microsoft account page",
  },
} satisfies Copy<typeof zh.MODPACK_CARD_COPY>;

export const MODPACK_PLAN_COPY = {
  titleUpdate: "Update modpack",
  titleSwitch: "Switch modpack version",
  subtitle: (from: string, to: string) => `${from} → ${to}`,
  authoredNote: "Names, version numbers and file names are provided by the modpack author",
  loading: "Reading the file list of the new version…",
  loadFailed: "Couldn't read the contents of the update",
  retry: "Retry",
  reimport: "Import again",
  viewBlocked: "View these files",
  reasonsTitle: "The following needs confirmation",
  reason: {
    mods_dir: (path: string) => `Mod file included in the modpack: ${path}`,
    binary_header: (path: string) => `Archive or program included in the modpack: ${path}`,
    code_in_pack: (path: string) => `Java program inside a resource pack or shader pack: ${path}`,
    executable_ext: (path: string) => `Executable file included in the modpack: ${path}`,
    lineChange: (from: string, to: string) => `The game version or loader will change: ${from} → ${to}`,
    massDelete: (removed: number, tracked: number) => `${removed} of ${files(tracked)} in the modpack record will be removed, more than half`,
    largeDownload: (size: string) => `${size} needs to be downloaded`,
    modifiedAfterPublish: "The target version was changed after release",
    downgrade: "The target version was released before the current version",
  },
  trustNote: "Files included in the modpack come from its author and can run any program on this computer. Update only if you trust the author.",
  scriptsNote: "Scripts and config files can also run code indirectly. The checks above don't cover them.",
  kvDownload: "Download size",
  kvMods: "Mods",
  modsSummary: (added: number, updated: number, removed: number) => `${added} added · ${updated} updated · ${removed} removed`,
  kvLoader: "Loader",
  loaderChange: (from: string, to: string) => `${from} → ${to}, installed automatically with the update`,
  loaderNoVersion: (loader: string) => `${loader} (unknown version)`,
  backfill: (platform: Platform, version: string) =>
    `Before the first update, existing files will be recorded based on ${version} as currently provided by ${PACK_SOURCE_COPY.platformName(platform)}.`,
  missingTitle: "Files no longer in the instance",
  missingNote: "These files belong to the current version but are no longer in the instance. Files you uncheck won't be added back, now or in later updates.",
  missingRestore: (path: string) => `Add back ${path}`,
  missingRestoreAll: "Add all back",
  stopNotDelete: "To stop using a mod, disable it on the Mods tab instead of deleting it.",
  downgradeWarn: olderMods,
  lineWarn: "Changing the game version or loader may damage worlds.",
  noChanges: "This version matches the current files",
  cancel: "Cancel",
  confirmUpdate: "Update",
  confirmSwitch: "Switch version",
} satisfies Copy<typeof zh.MODPACK_PLAN_COPY>;

export const MODPACK_CHANGES_COPY = {
  added: "Added mods",
  updated: "Updated mods",
  removed: "Removed mods",
  fromPack: "Included in modpack",
  packFiles: (n: number) => `${files(n)} included in the modpack changed`,
  scripts: (n: number) => `${n === 1 ? "1 script" : `${n} scripts`} changed`,
  replaced: "Files reset to the modpack's version",
  replacedNote: "These files had been modified. The modified files will be moved to the backup.",
  replacedDoneNote: "These files had been modified. The modified files were moved to the backup, and will be put back when you go back to the previous version.",
  kept: "Config files kept as they are",
  keptNote: "The modpack provides new versions of these config files, but they had been modified, so their existing contents are kept.",
  withheld: "Files left out",
  withheldNote: "The modpack tries to add these files, but they're executable files, so updates leave them out.",
  reenabled: "Mods that may be enabled again",
  reenabledNote: "These mods had been disabled. Their file names are different in the new version, so they may be enabled again after the update. Check them on the Mods tab.",
  unlinked: "Files left unchanged",
  unlinkedNote: "When the interrupted operation was continued or reverted, these files didn't match any record. They were left unchanged and removed from the modpack record.",
  showAll: (n: number) => `Show all ${n}`,
  showLess: "Show less",
} satisfies Copy<typeof zh.MODPACK_CHANGES_COPY>;

export const MODPACK_HISTORY_COPY = {
  title: "Update history",
  empty: "No update history yet",
  loadFailed: "Couldn't read the update history",
  retry: "Retry",
  kind: { update: "Updated", rollback: "Rolled back", finish: "Continued", revert: "Reverted", unknown: "Other" },
  entry: (from: string, to: string) => `${from} → ${to}`,
  loader: (from: string, to: string) => `Loader ${from} → ${to}`,
  expand: (entry: string) => `Details for ${entry}`,
  rollback: "Go back to the previous version",
  close: "Close",
} satisfies Copy<typeof zh.MODPACK_HISTORY_COPY>;

const ROLLBACK_ACK = "Go back to this version anyway";

export const MODPACK_ROLLBACK_COPY = {
  title: "Roll back the modpack?",
  body: (from: string, to: string) => `The modpack will go back from ${from} to ${to}. Files replaced during the update will be restored from the backup.`,
  modsOlder: olderMods,
  loading: "Reading the backup…",
  loadFailed: "Couldn't read the backup",
  takenDownTitle: (platform: Platform) => `The previous version is no longer in the version list on ${PACK_SOURCE_COPY.platformName(platform)}`,
  takenDownBody: TAKEN_DOWN_BODY,
  takenDownAck: ROLLBACK_ACK,
  ackRequired: `Select “${ROLLBACK_ACK}” first`,
  unknownListing: (platform: Platform) =>
    `Couldn't connect to ${PACK_SOURCE_COPY.platformName(platform)}, so it's unclear whether the previous version is still on the platform.`,
  cancel: "Cancel",
  confirm: "Roll back",
} satisfies Copy<typeof zh.MODPACK_ROLLBACK_COPY>;
