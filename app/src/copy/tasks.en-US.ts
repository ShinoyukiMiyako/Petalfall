// 下载任务文案的英文译表，与 tasks.zh-CN.ts 同名同形；各条用在哪里、为什么这么分，注释写在源表里。
// 任务标题都是以动词开头的短语（「Install Sodium」），失败通知把它接在 Couldn't 后面，见 couldnt。

import { formatBytes } from "../domain/format";
import type { BaseConflictReason, TemplateSkipReason } from "../ipc/instances";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.en-US";
import { optifineLabel, versionWithKnownLoader, versionWithLoader } from "./loader-version";
import type * as zh from "./tasks.zh-CN";

const counted = (count: number, one: string, many: string): string => `${count} ${count === 1 ? one : many}`;
const mods = (count: number): string => counted(count, "mod", "mods");
const dependencies = (count: number): string => counted(count, "dependency", "dependencies");

const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

/** 「a」「a and b」「a, b, and c」。 */
const joined = (items: readonly string[]): string => LIST.format(items);

/** 写出 shown 这几项，其余的只写还有几项。 */
const listed = (shown: readonly string[], total: number): string => joined(total > shown.length ? [...shown, `${total - shown.length} more`] : shown);

/** 任务标题接在 Couldn't 后面：「Install Sodium」写成「Couldn't install Sodium」。 */
const couldnt = (title: string): string => `Couldn't ${title.charAt(0).toLowerCase()}${title.slice(1)}`;

export const TASK_STATUS_LABEL = {
  queued: "Queued",
  running: "Downloading",
  paused: "Paused",
  done: "Completed",
  failed: "Failed",
  cancelled: "Canceled",
} satisfies Copy<typeof zh.TASK_STATUS_LABEL>;

export const LOCAL_RUNNING_LABEL = {
  modpack_export: "Packing",
  world_backup: "Packing",
  world_restore: "Restoring",
  instance_move: "Moving",
  instance_clone: "Duplicating",
  world_import: "Importing",
  world_copy: "Copying",
} satisfies Copy<typeof zh.LOCAL_RUNNING_LABEL>;

export const TASK_KIND_LABEL = {
  game: "Game",
  loader: "Loader",
  mod: "Mod",
  modpack: "Modpack",
  java: "Java",
  resourcepack: "Resource pack",
  shader: "Shader pack",
  datapack: "Data pack",
  repair: "Game",
  world_backup: "World",
  world_restore: "World",
  modpack_export: "Export",
  instance_move: "Move",
  instance_clone: "Duplicate",
  instance_upgrade: "Upgrade",
  world_import: "World",
  world_copy: "World",
} satisfies Copy<typeof zh.TASK_KIND_LABEL>;

/** 任务详情里写实例名的写法。改名时 tasks.ts 的 renamedDetail 靠这对引号认出句子里的实例名，换写法要连那边一起改。 */
const instanceMention = (name: string): string => `“${name}”`;

export const TASK_TEXT = {
  createTitle: (mcVersion, loader, loaderVersion, optifine) => `Install ${versionWithLoader(mcVersion, loader, loaderVersion, " + ")}${optifine === null ? "" : ` + ${optifineLabel(optifine)}`}`,
  createDetail: (name) => `New instance ${instanceMention(name)}`,
  modpackTitle: (name) => `Import modpack ${name}`,
  subscribeTitle: (name) => `Subscribe to modpack ${name}`,
  modpackDetail: (version, modCount) => (modCount === null ? version : `${version} · ${mods(modCount)}`),
  modpackUpdateTitle: (pack) => `Update modpack ${pack}`,
  modpackRollbackTitle: (pack) => `Roll back modpack ${pack}`,
  modpackResumeTitle: (pack) => `Continue the interrupted operation on modpack ${pack}`,
  modpackRevertTitle: (pack) => `Revert modpack ${pack} to the version before the interruption`,
  modpackAdoptTitle: (pack) => `Use the config files from modpack ${pack}`,
  modpackAdoptRevertTitle: (pack) => `Revert the config file switch for modpack ${pack}`,
  modpackAdoptDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  modpackUpdateDetail: (from, to, instance) => `${from} → ${to} · ${instanceMention(instance)}`,
  repairTitle: (name) => `Download missing files for “${name}”`,
  reinstallLoaderTitle: (name) => `Reinstall the loader for “${name}”`,
  repairDetail: (mcVersion, loader, loaderVersion, optifine) => `${versionWithKnownLoader(mcVersion, loader, loaderVersion)}${optifine === null ? "" : ` · ${optifineLabel(optifine)}`}`,
  repairDetailUnknown: "Couldn't read the game version",
  installTitle: (name) => `Install ${name}`,
  installDetail: (instance, count) => (count > 0 ? `To ${instanceMention(instance)}, with ${dependencies(count)}` : `To ${instanceMention(instance)}`),
  installWorldDetail: (instance, world) => `To ${instanceMention(instance)} · World ${world}`,
  installVersionDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  updateTitle: (modName) => `Update ${modName}`,
  updateDetail: (from, to, instance) => `${from} → ${to} · ${instanceMention(instance)}`,
  switchTitle: (modName) => `Change the version of ${modName}`,
  updateAllTitle: (count) => `Update ${mods(count)}`,
  updateAllDetail: instanceMention,
  updateDetailWithDeps: (detail, deps) => `${detail} · ${deps}`,
  starterTitle: (count) => `Install ${counted(count, "starter mod", "starter mods")}`,
  starterDetail: instanceMention,
  depRepairTitle: "Install missing dependencies",
  depRepairDetail: (instance, count) => `Missing dependencies of ${mods(count)} in ${instanceMention(instance)}`,
  javaTitle: (major) => `Download Java ${major}`,
  saveTitle: (name) => `Download ${name}`,
  saveDetail: (folder) => `Save to ${folder}`,
  javaDetailPending: "Mojang runtime · Manual",
  javaDetail: (version) => `Mojang ${version} · Manual`,
  javaUpdateTitle: (major) => `Update Java ${major}`,
  javaUpdateDetailPending: "Mojang runtime · Update",
  javaUpdatedDetail: (version) => `Mojang ${version} · Updated`,
  javaUpdateDeferredDetail: (version) => `Mojang ${version} · Waiting to replace`,
  javaCurrentDetail: (version) => `Mojang ${version} · Up to date`,
  backupTitle: (world) => `Back up “${world}”`,
  exportWorldTitle: (world) => `Export “${world}”`,
  restoreTitle: (world) => `Restore “${world}”`,
  importWorldsTitle: (names) => (names.length === 1 ? `Import world “${names[0]}”` : `Import ${names.length} worlds`),
  copyWorldsTitle: (names) => (names.length === 1 ? `Copy “${names[0]}”` : `Copy ${names.length} worlds`),
  copyWorldsDetail: (from, to) => (from === to ? instanceMention(from) : `${instanceMention(from)} → ${instanceMention(to)}`),
  switchIsolationTitle: "Change version isolation",
  backupDetail: instanceMention,
  exportTitle: (name) => `Export modpack ${name}`,
  exportDetail: (version, instance) => `${version} · ${instanceMention(instance)}`,
  moveTitle: (instance) => `Move ${instanceMention(instance)}`,
  moveDetail: (targetName, target) => `To ${targetName} · ${target}`,
  cloneTitle: (instance) => `Duplicate ${instanceMention(instance)}`,
  cloneDetail: (newName) => `New instance ${instanceMention(newName)}`,
  upgradeTitle: (instance) => `Upgrade ${instanceMention(instance)}`,
  upgradeDetail: (mcVersion, loader, loaderVersion) => `To ${versionWithKnownLoader(mcVersion, loader, loaderVersion)}`,
  addLoaderTitle: (instance, loader) => `Install ${loader} on ${instanceMention(instance)}`,
  addLoaderDetail: (mcVersion, loader, loaderVersion) => versionWithKnownLoader(mcVersion, loader, loaderVersion),
  queuePosition: (n) => `Queued · #${n} in line`,
  attempt: (k) => `Attempt ${k}`,
} satisfies Copy<typeof zh.TASK_TEXT>;

export const FOREIGN_TASK_TEXT = {
  title: (launcher, name) => `Import ${name} from ${launcher}`,
  detail: (mcVersion, loader) => `${mcVersion} · ${loader}`,
} satisfies Copy<typeof zh.FOREIGN_TASK_TEXT>;

export const INSTALL_PHASE_LABEL = {
  metadata: "Getting version info",
  loader_profile: "Getting loader info",
  libraries: "Downloading game files",
  assets: "Downloading assets",
  natives: "Extracting native libraries",
  loader_queue: "Waiting for another install",
  java: "Preparing Java",
  loader_installer: "Downloading loader installer",
  loader_libraries: "Downloading loader libraries",
  loader_processors: "Running the loader installer",
  optifine_download: "Downloading OptiFine",
  optifine_patch: "Installing OptiFine",
  verify: "Verifying game files",
  template: "Applying default settings",
  modpack_download: "Downloading the modpack",
  modpack_read: "Reading the modpack",
  modpack_files: "Getting mods and other files",
  modpack_overrides: "Extracting included files",
  move_dependencies: "Adding missing shared files",
  move_copy: "Copying instance and backups",
  move_verify: "Verifying the copied files",
  move_commit: "Moving into the new directory",
  export_hash: "Reading mod files",
  export_identify: "Looking up mods on Modrinth",
  export_pack: "Packing files",
  export_verify: "Verifying exported modpack",
  restore_verify: "Verifying the backup",
  restore_extract: "Extracting the backup",
  restore_commit: "Placing the restored world",
  modpack_sync_plan: "Checking the new version",
  modpack_sync_fetch: "Downloading new version files",
  modpack_sync_apply: "Replacing files in the instance",
  modpack_sync_restore: "Restoring previous version",
  modpack_sync_resume: "Resolving interrupted update",
  modpack_sync_adopt: "Getting the modpack's config files",
  foreign_read: "Reading instance info",
  foreign_copy: "Copying instance files",
  clone_copy: "Copying instance files",
  clone_commit: "Creating the new instance",
  upgrade_carry: "Copying worlds and settings",
  upgrade_backup: "Backing up worlds",
  upgrade_mods: "Updating mods",
} satisfies Copy<typeof zh.INSTALL_PHASE_LABEL>;

export const PHASE_LINE = {
  long: (at, count, label) => `Step ${at} of ${count}: ${label}`,
  short: (at, count, label) => `${label} · Step ${at}/${count}`,
} satisfies Copy<typeof zh.PHASE_LINE>;

export const RETRY_GAME_DIR_REASON = {
  elsewhere: (dir) => `This task was started in the game directory ${dir}. Switch back to it, then retry`,
  unknownOrigin: "This task was recorded by an older version that didn't save its game directory, so it can't be retried. Start it again if it's still needed",
  currentUnknown: "The current game directory hasn't been read yet. Retry once it has",
} satisfies Copy<typeof zh.RETRY_GAME_DIR_REASON>;

export const RETRY_REPEATS_REASON = "Retrying as is would give the same result" satisfies Copy<typeof zh.RETRY_REPEATS_REASON>;

const quoted = (name: string): string => `“${name}”`;

/** 主语是几个实例：「The instance “a” depends」「The instances “a” and “b” depend」。 */
const instances = (shown: readonly string[], total: number, one: string, many: string): string =>
  total === 1 ? `The instance ${listed(shown.map(quoted), total)} ${one}` : `The instances ${listed(shown.map(quoted), total)} ${many}`;

export const MOVE_FOLLOW_UP = {
  play_records: (reason) => `Play history couldn't be moved with the instance: ${reason}`,
  world_backups: (reason) => `World backups couldn't be moved with the instance: ${reason}`,
  base_record: (instance, reason) =>
    `The Library may not show “${instance}” after you switch to the target game directory. ${APP_NAME_EN} will try to fix this the next time it opens. The instance couldn't be removed from that directory's list of base versions: ${reason}`,
  cleanup: (path, reason) => `${path} is still in the original location and couldn't be deleted: ${reason}`,
  config: (reason) => `${APP_NAME_EN} will save its settings again the next time it opens. They couldn't be saved this time: ${reason}`,
} satisfies Copy<typeof zh.MOVE_FOLLOW_UP>;

const BASE_CONFLICT_WHY: Readonly<Record<BaseConflictReason, string>> = {
  differs: "but its contents are different",
  missing_json: "but it has no version JSON",
  unreadable_json: "but its version JSON can't be parsed",
};

export const BASE_CONFLICT = {
  blocked: (path, id, why) => `The folder ${path} in the target game directory has the same name as “${id}”, a version this instance depends on, ${BASE_CONFLICT_WHY[why]}, so that version can't be placed there`,
  hasDependents: (blocked, shown, total) => `${blocked}. ${instances(shown, total, "in the target game directory runs", "in the target game directory run")} on that folder, so it can't be replaced. Move to a different game directory instead`,
  listed: (blocked) => `${blocked}. That version is shown in the target game directory's Library. Switch there and rename or delete it, then move again`,
  unused: (blocked) => `${blocked}. That folder is a base version ${APP_NAME_EN} left behind earlier. No instance uses it and the Library doesn't show it. Delete or rename the folder manually, then move again`,
  all: (conflicts) => conflicts.join(". "),
} satisfies Copy<typeof zh.BASE_CONFLICT>;

export const MOVE_BLOCKER = {
  same_directory: "The target is the game directory this instance is already in",
  target_inside_source: "The target folder is inside this instance's folder",
  name_taken: "The target game directory already has a version with this name. Rename this instance before moving it",
  has_dependents: (shown, total) => `${instances(shown, total, "depends", "depend")} on this one. Move or delete ${total === 1 ? "it" : "them"} first`,
  links: (shown, total) => `This instance contains symbolic links or directory junctions: ${listed(shown, total)}. Links like these can't be copied or deleted during a move. Replace them with regular folders first`,
  base_conflict: (bases) =>
    bases.length === 1
      ? `The target game directory already has a version with the same name but different contents: ${bases[0]}. The version this instance depends on can't be placed there`
      : `The target game directory already has versions with the same names but different contents: ${joined(bases)}. The versions this instance depends on can't be placed there`,
  insufficient_space: (needed, available) => `Not enough space on the target drive: ${needed} needed, ${available} free`,
  pending: `The last move of this instance was interrupted and hasn't been finished. Reopen ${APP_NAME_EN} while both game directories are accessible to finish it automatically`,
  source_changed: "The current game directory has changed. Switch back to the one this move was started in, then retry",
} satisfies Copy<typeof zh.MOVE_BLOCKER>;

export const CLONE_BLOCKER = {
  not_ready: (reason) => `The instance needs to be repaired first: ${reason}`,
  links: "The instance folder contains symbolic links or directory junctions, so it can't be duplicated",
  insufficient_space: (needed, available) => `Not enough disk space: ${needed} needed, ${available} free`,
} satisfies Copy<typeof zh.CLONE_BLOCKER>;

export const UPGRADE_BLOCKER = {
  not_ready: (reason) => `The instance needs to be repaired first: ${reason}`,
  not_isolated: "Version isolation is off for this instance, so it shares mods and worlds with other instances and can't be upgraded on its own",
  has_dependents: (dependents) => `${instances(dependents, dependents.length, "depends", "depend")} on this one, so it can't be upgraded`,
  external_loader: (name) => `${name} is installed. Only Fabric, Quilt, Forge, and NeoForge instances can be upgraded`,
  current_unknown: (reason) => `Couldn't read the current game version or loader: ${reason}`,
  same_as_current: "The target is the same as the current version",
} satisfies Copy<typeof zh.UPGRADE_BLOCKER>;

export const ADD_LOADER_BLOCKER = {
  not_isolated: "Version isolation is off for this instance, so it shares mods and worlds with other instances and a loader can't be installed on it alone",
  has_dependents: (dependents) => `${instances(dependents, dependents.length, "depends", "depend")} on this one, so a loader can't be installed on it`,
  external_loader: (name) => `${name} is installed, so another loader can't be installed`,
} satisfies Copy<typeof zh.ADD_LOADER_BLOCKER>;

export const FAILURE_REASON = {
  interrupted: `Interrupted when ${APP_NAME_EN} closed`,
  moveInterrupted: `Interrupted when ${APP_NAME_EN} closed, then resolved automatically when it reopened: the instance is either in the target game directory or still in its original place`,
  moveVerifyFailed: "The copied files don't match the originals. The move was abandoned and the originals weren't changed",
  gameDirChanged: "The current game directory has changed. Switch back to the one this task was started in, then retry",
  networkFailed: "Network connection failed",
  hashMismatch: "The downloaded file doesn't match the official record",
  unsafePath: "The version files contain paths outside the game directory, so they weren't written",
  modFileUnsupported: "The file to install isn't a .jar. This version only supports mods in .jar format",
  curseforgeKeyRejected: `Couldn't connect to CurseForge. Updating ${APP_NAME_EN} may fix this`,
  curseforgeKeyMissing: "Some files can only be downloaded from CurseForge. Set the PETALFALL_CURSEFORGE_API_KEY environment variable first",
  blockedFiles: (count) => `${counted(count, "file has", "files have")} to be downloaded manually from the CurseForge website`,
  unsupportedCompression: "The modpack uses an unsupported compression method. Retry with the original file published by the modpack's author",
  worldInUse: "This world is open in the game",
  worldBackupCorrupt: "The backup file is damaged and can't be restored",
  worldBackupNotFound: "This backup no longer exists",
  exportCheckFailed: "The exported file failed verification and was deleted",
  signed: {
    linkInvalid: "The subscription link isn't valid. Check the full link with the server owner, then retry",
    manifestUnreachable: "Couldn't get the modpack manifest. Check the network connection, or retry later",
    manifestInvalid: "The modpack manifest isn't valid and can't be applied. Ask the server owner to fix it, then retry",
    needsNewerLauncher: `This modpack manifest needs a newer version of ${APP_NAME_EN}. Update ${APP_NAME_EN}, then retry`,
    signatureInvalid: "The modpack manifest failed signature verification, so it wasn't applied",
    unknownSigner: "The signer of this modpack manifest doesn't match the current subscription, so it wasn't applied",
    signerRevoked: "This modpack's signing key has been revoked, so it can't be synced. Unsubscribe on the modpack card",
    previewStale: "The modpack manifest changed after it was confirmed. Check the preview again before subscribing",
    hostRefused: "The download URL points to a host or address that isn't allowed, so the download was refused",
    notSubscribed: "This instance isn't subscribed to a self-hosted modpack",
    passphraseWrong: "The private key passphrase is incorrect. Enter it again",
    backupRequired: "The signing key hasn't been exported to a backup file yet. Back it up before publishing",
    backupInvalid: "The signing key backup file can't be read. Make sure the selected file is complete",
    keyMismatch: "The private key in the backup file doesn't match this modpack's current signing key",
    publisherExists: "This computer already has a signing key for this modpack ID. Change the modpack ID, then retry",
    keyFailed: "Couldn't generate or decrypt the signing key. Try again",
    signerCorrupt: "The signing private key saved on this computer is damaged. Restore it from the backup file, or replace the signing key with the backup key, then publish again",
    destinationNotEmpty: "The destination folder isn't empty. Choose an empty folder or create a new one",
  },
} satisfies Copy<typeof zh.FAILURE_REASON>;

export const NEXT_LAUNCH_SUFFIX = " · Takes effect at next launch" satisfies Copy<typeof zh.NEXT_LAUNCH_SUFFIX>;

export const ALL_MODS_LATEST = "All mods are up to date" satisfies Copy<typeof zh.ALL_MODS_LATEST>;

const TEMPLATE_SKIP_REASON: Readonly<Record<TemplateSkipReason, string>> = {
  disabled: `“Use default settings” for new instances is off in Settings > ${SETTINGS_SECTION_LABEL.game}`,
  empty: "No default settings were found during installation. They may have been cleared",
  shared_working_dir: "This instance shares the settings in .minecraft with other instances that aren't isolated",
};

export const LANDED_ELSEWHERE = {
  body: (dir) => `This instance is in the game directory ${dir}. Switch back to it to launch the instance`,
  withMissed: (dir, missed) => `This instance is in the game directory ${dir}, which is no longer the current one, so ${missed}. Switch back to it to launch the instance`,
  coverAndPin: "its cover wasn't set and it wasn't pinned to the sidebar",
  cover: "its cover wasn't set",
  pin: "it wasn't pinned to the sidebar",
  launch: "it wasn't launched",
} satisfies Copy<typeof zh.LANDED_ELSEWHERE>;

export const UPGRADED_MODS = {
  migrated: (count, first) => `${first ? mods(count) : count} updated`,
  disabled: (count, first) => `${first ? mods(count) : count} disabled`,
  failed: (count, first) => `${first ? mods(count) : count} failed to update`,
  all: (parts) => parts.join(", "),
  none: "No mods needed changes",
} satisfies Copy<typeof zh.UPGRADED_MODS>;

export const MIXED_REASONS = "They failed for different reasons" satisfies Copy<typeof zh.MIXED_REASONS>;

export const PACK_LANDED = {
  resourcePackActive: "This resource pack is enabled",
  resourcePackIdle: "Enable it on the instance's Resources tab",
  shaderActive: (instance) => `It's the active shader pack in “${instance}”`,
  shaderIdle: (instance) => `Added to “${instance}”. Select it in the shader pack list in the game`,
  datapack: (world) => `Added to the world “${world}”`,
  datapackNoWorld: "This instance has no worlds yet. When creating a new world, select this data pack under Data Packs",
  withReplaced: (state) => `${state}. The old file was moved to the Recycle Bin`,
} satisfies Copy<typeof zh.PACK_LANDED>;

const SEE_DOWNLOADS = "See Downloads for progress";

const backupSizeLine = (size: number, pruned: number): string =>
  pruned > 0 ? `${formatBytes(size)} · ${counted(pruned, "old automatic backup", "old automatic backups")} cleaned up` : formatBytes(size);

export const TASK_TOAST = {
  ready: (name) => ({ title: `“${name}” is installed` }),
  readyElsewhere: (name, body) => ({ title: `“${name}” is ready`, body }),
  importedElsewhere: (name, body) => ({ title: `“${name}” was imported`, body }),
  imported: (name, modCount) => (modCount === null ? { title: `“${name}” was imported` } : { title: `“${name}” was imported`, body: `Includes ${mods(modCount)}` }),
  subscribed: (name) => ({ title: `Subscribed and created the instance “${name}”` }),
  repaired: (name) => ({ title: `“${name}” was repaired` }),
  modpackUpdated: (instance, version) => ({ title: "Modpack updated", body: `“${instance}” is now on ${version}` }),
  modpackRolledBack: (instance, version) => ({ title: "Modpack rolled back", body: `“${instance}” is back on ${version}` }),
  modpackAdopted: (instance, version) => ({ title: "Switched to the modpack's config files", body: `“${instance}” now uses the config files from ${version}` }),
  modpackAdoptReverted: (instance) => ({ title: "Config file switch reverted", body: `“${instance}” is back on the config files it used before the switch` }),
  modpackResolved: (instance, version) => ({ title: "Interrupted modpack operation resolved", body: `“${instance}” is now on ${version}` }),
  modpackBodyWithUnlinked: (body, unlinked) => `${body}. ${unlinked}`,
  loaderReinstalled: (name) => ({ title: `The loader for “${name}” was reinstalled` }),
  installFinishedBeforeInterrupt: (name) => ({ title: `“${name}” is installed` }),
  modInstalled: (mod, count, kept, instance) => ({
    title: count > 0 ? `Installed ${mod} and ${dependencies(count)}` : `Installed ${mod}`,
    body: kept > 0 ? `Added to “${instance}”, keeping ${dependencies(kept)} it already had` : `Added to “${instance}”`,
  }),
  modUpdated: (mod, instance) => ({ title: `Updated ${mod}`, body: `“${instance}” · The old version was kept, so you can roll back` }),
  modsUpdated: (count, instance) => ({ title: `Updated ${mods(count)}`, body: `“${instance}” · The old versions were kept, so you can roll back` }),
  modSwitched: (mod, version, instance) => ({ title: `Changed ${mod} to ${version}`, body: `“${instance}” · The previous version was kept, so you can roll back` }),
  modSwitchedBehind: (mod, version, instance) => ({ title: `Changed ${mod} to ${version}`, body: `“${instance}” · Update checks will still offer newer versions` }),
  updateDepsSkipped: (instance, notes) => ({ title: `“${instance}” has ${counted(notes.length, "dependency that needs", "dependencies that need")} attention`, body: notes.join(". ") }),
  modsAlreadyLatest: (instance) => ({ title: ALL_MODS_LATEST, body: `“${instance}”` }),
  resourcePack: (name, body) => ({ title: `Installed resource pack ${name}`, body }),
  resourcePackUpdated: (name, body) => ({ title: `Updated resource pack ${name}`, body }),
  shader: (name, body) => ({ title: `Installed shader pack ${name}`, body }),
  shaderUpdated: (name, body) => ({ title: `Updated shader pack ${name}`, body }),
  datapack: (name, body) => ({ title: `Installed data pack ${name}`, body }),
  datapackUpdated: (name, body) => ({ title: `Updated data pack ${name}`, body }),
  java: (major) => ({ title: `Java ${major} is ready`, body: "Instances that need this Java will use it automatically" }),
  javaPinned: (major, instance) => ({ title: `Java ${major} is ready`, body: `“${instance}” will use it at next launch` }),
  javaUpdated: (major, version) => ({ title: `Java ${major} updated to ${version}` }),
  javaUpdateDeferred: (major, version) => ({ title: `Java ${major} is in use and wasn't updated`, body: `Version ${version} has been downloaded and will replace it at the next update` }),
  javaCurrent: (major) => ({ title: `Java ${major} is up to date` }),
  javaElsewhere: (major, instance, dir) => ({ title: `Java ${major} is ready`, body: `“${instance}” is in the game directory ${dir}. Switch back to it to launch the instance` }),
  javaNotPinned: (major, instance, dir) => ({
    title: `Java ${major} is ready`,
    body: `“${instance}” wasn't set to use this Java because it's in another game directory, ${dir}. Switch back to it and choose Java ${major} in the instance settings`,
  }),
  finished: (title) => ({ title: `Completed: ${title}` }),
  failed: (title, reason) => ({ title: couldnt(title), body: reason }),
  repairFailed: (title, reason) => ({ title: couldnt(title), body: reason }),
  importFailed: (instance, reason) => ({ title: `Couldn't import “${instance}”`, body: reason }),
  exportStarted: (name) => ({ title: `Started exporting “${name}”`, body: SEE_DOWNLOADS }),
  exported: (name, bundled) =>
    bundled > 0
      ? { title: `Exported “${name}”`, body: `${counted(bundled, "mod is", "mods are")} bundled in the file. Before sharing it, make sure the authors allow redistribution` }
      : { title: `Exported “${name}”` },
  exportFailed: (title, reason) => ({ title: couldnt(title), body: reason }),
  moveStarted: (instance) => ({ title: `Started moving “${instance}”`, body: SEE_DOWNLOADS }),
  moved: (instance, targetName) => ({ title: `Moved to “${targetName}”`, body: `“${instance}” is no longer in the current game directory` }),
  moveFollowUps: (instance, items) => ({ title: `“${instance}” was moved, but ${counted(items.length, "item needs", "items need")} attention`, body: items.join(". ") }),
  moveQueueCancelled: (instance, titles) => ({
    title: `Canceled ${counted(titles.length, "queued task", "queued tasks")}`,
    body: `“${instance}” is no longer in the current game directory, so ${titles.length === 1 ? "this task" : "these tasks"} would have failed. Switch to its new game directory and start again: ${titles.join(", ")}`,
  }),
  moveFailed: (title, reason) => ({ title: couldnt(title), body: reason }),
  cloneStarted: (instance) => ({ title: `Started duplicating “${instance}”`, body: SEE_DOWNLOADS }),
  cloned: (newName) => ({ title: `Duplicated as “${newName}”`, body: "The new instance is in the Library" }),
  upgradeStarted: (instance) => ({ title: `Started upgrading “${instance}”`, body: SEE_DOWNLOADS }),
  loaderStarted: (instance, loader) => ({ title: `Started installing ${loader} on “${instance}”`, body: SEE_DOWNLOADS }),
  loaderAdded: (instance, loader, version) => ({ title: `${loader} ${version} was installed on “${instance}”` }),
  findModsAction: "Go to Discover",
  upgraded: (instance, to, body) => ({ title: `“${instance}” was upgraded to ${to}`, body }),
  reverted: (instance) => ({
    title: `Rolled back the upgrade of “${instance}”`,
    body: "The game version, loader, and mods are back to how they were before the upgrade. Worlds weren't changed. To restore them, go to World backups and choose a backup made before the upgrade",
  }),
  switchAction: "Switch directory",
  failedMany: (count, body) => ({ title: `${counted(count, "download", "downloads")} failed`, body }),
  cancelled: (title) => ({ title: `Canceled: ${title}` }),
  cancelledKeeping: (title) => ({ title: `Canceled: ${title}`, body: "Downloaded files are kept for 7 days, so installing this modpack again within that time won't download them again" }),
  worldFailed: (title, reason) => ({ title: couldnt(title), body: reason }),
  backupStarted: (world) => ({ title: `Started backing up “${world}”`, body: SEE_DOWNLOADS }),
  worldBackedUp: (world, size, pruned) => ({ title: `Backed up “${world}”`, body: backupSizeLine(size, pruned) }),
  worldBackedUpElsewhere: (world, size, pruned, dir) => ({
    title: `Backed up “${world}”`,
    body: `${backupSizeLine(size, pruned)} · The backup is in the game directory ${dir}. Switch back to it to view the backup`,
  }),
  worldExported: (world, path) => ({ title: `Exported “${world}”`, body: path }),
  saveEnqueued: (name, folder) => ({ title: `Added to the download queue: ${name}`, body: `Saving to ${folder}` }),
  saved: (file, path) => ({ title: `Saved “${file}”`, body: path }),
  worldRestored: (world, previousInRecycleBin) =>
    previousInRecycleBin ? { title: `Restored “${world}”`, body: "The previous world was moved to the Recycle Bin" } : { title: `Restored “${world}”` },
  worldRestoredAs: (world, dir) => ({ title: `Restored “${world}”`, body: `A world with the same name already exists, so it was saved as “${dir}”` }),
  worldsImported: (names) => ({ title: names.length === 1 ? `Imported world “${names[0]}”` : `Imported ${names.length} worlds` }),
  worldsCopied: (names, target) => {
    const title = names.length === 1 ? `Copied “${names[0]}”` : `Copied ${names.length} worlds`;
    return target === null ? { title } : { title, body: `Copied to “${target}”` };
  },
  isolationSwitched: (names) => {
    const title = "Version isolation changed";
    if (names.length === 0) return { title };
    return { title, body: names.length === 1 ? `Copied “${names[0]}”` : `Copied ${names.length} worlds` };
  },
  viewBackupsAction: "View backups",
  openContainingAction: "Show in folder",
  duplicate: (name) => ({ title: `${name} is already in the download queue` }),
  starterInstalled: (instance, count) => ({ title: `Installed ${mods(count)} in “${instance}”` }),
  depRepaired: (instance) => ({ title: `Installed the missing dependencies in “${instance}”` }),
  templateSkipped: (instance, reason) => ({ title: `Default settings weren't applied to “${instance}”`, body: TEMPLATE_SKIP_REASON[reason] }),
  assetsMissing: (instance, count) => ({ title: `${counted(count, "asset file", "asset files")} for “${instance}” didn't finish downloading`, body: "Missing files will be downloaded automatically before the game launches" }),
  alreadyInstalled: (name, instance) => ({ title: `${name} is already installed in “${instance}”` }),
  enqueued: (name, targets) => ({
    title: `Added to the download queue: ${name}`,
    body: targets.length === 1 ? `Installing to “${targets[0]}”` : `Installing to ${counted(targets.length, "instance", "instances")}. ${SEE_DOWNLOADS}`,
  }),
  enqueuedWorlds: (name, worlds) => ({ title: `Added to the download queue: ${name}`, body: `Installing to ${counted(worlds, "world", "worlds")}. ${SEE_DOWNLOADS}` }),
  launchAction: "Play",
  lockVersionAction: "Lock this version",
  revealAction: "Show in folder",
  retryAction: "Retry",
  viewAction: "View",
} satisfies Copy<typeof zh.TASK_TOAST>;
