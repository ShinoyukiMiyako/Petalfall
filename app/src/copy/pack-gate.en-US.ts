// 启动前整合包门禁弹窗正文文案的英文译表。

import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.en-US";
import type * as zh from "./pack-gate.zh-CN";

const files = (count: number) => (count === 1 ? "1 file" : `${count} files`);

export const PACK_GATE_DETAIL_COPY = {
  reason: {
    mods_dir: (path: string) => `Mod file included in the modpack: ${path}`,
    binary_header: (path: string) => `Archive or program included in the modpack: ${path}`,
    code_in_pack: (path: string) => `Java program inside a resource pack or shader pack: ${path}`,
    executable_ext: (path: string) => `Executable file included in the modpack: ${path}`,
    modifiedAfterPublish: "The target version was changed after release",
    lineChange: (from: string, to: string) => `The game version or loader will change: ${from} → ${to}`,
    downgrade: "The target version was released before the current version",
    massDelete: (removed: number, tracked: number) => `More than half of the files in the modpack record will be removed (${removed} of ${tracked})`,
    largeDownload: (size: string) => `${size} needs to be downloaded`,
  },
  kvMods: "Mods",
  modsSummary: (added: number, updated: number, removed: number) => `${added} added · ${updated} updated · ${removed} removed`,
  kvBundled: "Files included in the modpack",
  bundledChanged: (count: number) => `${count} changed`,
  kvScripts: "Scripts",
  scriptsChanged: (count: number) => `${count} changed`,
  kvReplaced: "Reset to the modpack's version",
  replaced: (count: number) => (count === 1 ? "1 file (the original will be moved to the backup)" : `${count} files (the originals will be moved to the backup)`),
  kvKept: "Existing config kept",
  kept: files,
  kvNotPlaced: "Files left out",
  notPlaced: (count: number) => (count === 1 ? "1 executable file" : `${count} executable files`),
  addedMods: "Added mods",
  updatedMods: "Updated mods",
  removedMods: "Removed mods",
  scriptsNote: "Scripts and config files can also run code indirectly. The checks above don't cover them.",
  olderMods: (count: number) =>
    `${count === 1 ? "1 mod will change to an older version" : `${count} mods will change to older versions`}. This may damage worlds, and you may not be able to join servers.`,
  fromPack: "Included in modpack",
  showAll: (total: number, hidden: number) => `Show all ${total} (${hidden} more)`,
  showLess: "Show less",
} satisfies Copy<typeof zh.PACK_GATE_DETAIL_COPY>;

export const SIGNED_SYNC_NOTICE_COPY = {
  blockTitle: {
    signature_invalid: "Manifest signature verification failed",
    unknown_signer: "Signer not endorsed",
    signer_revoked: "Signing key revoked",
    needs_newer_launcher: `${APP_NAME_EN} needs to be updated`,
    restricted_files_disabled: "This update depends on a download setting",
    http_only_downloads: "Unencrypted download address",
  },
  blockBody: {
    signature_invalid:
      "The manifest failed signature verification, so this update wasn't applied. The manifest may have been tampered with, or signed with a key that doesn't belong to the original signer.",
    unknown_signer: (keyId: string | null) =>
      `The manifest was signed with a new key that hasn't been endorsed${keyId === null ? "" : ` (key ID ${keyId})`}, so this update was refused. To change the signer, resubscribe with a new link on the modpack card.`,
    signer_revoked:
      `This modpack's signing key was revoked by the ${APP_NAME_EN} maintainers, so syncing and launching are blocked. The only option is to unsubscribe and disable the mods managed by the modpack.`,
    needs_newer_launcher: (capabilities: readonly string[]) =>
      `This modpack's manifest can only be applied by a newer version of ${APP_NAME_EN} (required capabilities: ${capabilities.join(", ")}). Update ${APP_NAME_EN} first.`,
    restricted_files_disabled: (count: number) =>
      `${
        count === 1
          ? "This modpack has 1 file whose author doesn't allow launchers to download it directly. To sync it,"
          : `This modpack has ${count} files whose authors don't allow launchers to download them directly. To sync them,`
      } “Download restricted CurseForge files automatically” must be turned on in Settings > ${SETTINGS_SECTION_LABEL.download}. That setting is currently off, so this update wasn't applied.`,
    http_only_downloads: (path: string) =>
      `The modpack manifest uses HTTPS, but the file “${path}” only has an unencrypted HTTP download address. HTTPS subscriptions don't download files without encryption, so this update wasn't applied. Please ask the server owner to switch to an HTTPS address.`,
  },
  confirmTitle: "These changes to the self-hosted modpack need confirmation",
  hostRole: {
    manifest: "Manifest host",
    files: "File host",
  },
  hostEncrypted: "Encrypted",
  hostUnencrypted: "Not encrypted",
  hostLan: "LAN",
  unencryptedNote: "The connection isn't encrypted: the contents are protected by the signature, but others on the network can see which files are downloaded.",
  gameChanged: (from: string, to: string) => `The game version or loader will change: ${from} → ${to}`,
  askModeWithVersion: (version: string, serial: number) => `New version ${version} (release ${serial}) is available, and updates are set to “Ask first”`,
  askModeSerialOnly: (serial: number) => `A new version (release ${serial}) is available, and updates are set to “Ask first”`,
  groupsChangedSubtitle: "Changes to the selected optional groups need confirmation before launch",
  groupsChangedUpdateSubtitle: "Changes to the selected optional groups need confirmation before updating",
  groupsAdded: (names: readonly string[]) => `${names.length === 1 ? "Optional group" : "Optional groups"} to add: ${names.join(", ")}`,
  groupsRemoved: (names: readonly string[]) => `${names.length === 1 ? "Optional group" : "Optional groups"} to remove: ${names.join(", ")}`,
  notice: {
    unreachableAsk: (serial: number | null) =>
      serial === null
        ? "Couldn't connect to the modpack server. The server owner requires confirmation when offline. Choose whether to launch with the last synced files."
        : `Couldn't connect to the modpack server. Release ${serial} was the last one synced to this computer. The server owner requires confirmation when offline. Choose whether to launch with the last synced files.`,
    unreachableLaunch: (serial: number | null) =>
      serial === null
        ? "Couldn't connect to the modpack server. The game will launch with the version last synced to this computer."
        : `Couldn't connect to the modpack server. The game will launch with release ${serial}, the last one synced to this computer.`,
    expiredWithDate: (date: string) =>
      `This manifest expired on ${date}. The server owner hasn't re-signed it in a long time, so its changes weren't applied and the game will launch with the current version.`,
    expired: "This manifest has expired. The server owner hasn't re-signed it in a long time, so its changes weren't applied and the game will launch with the current version.",
    retired: "This modpack has been retired. Updates are no longer synced, and the game will launch with the current version.",
    moved: (to: string) => `This modpack has moved to a new address (${to}). The new address will be used once the new host is confirmed.`,
    signerRotated: (fingerprint: string) => `The signer has switched to a new, endorsed key. New signer's fingerprint: ${fingerprint}.`,
    newGroups: (names: readonly string[]) =>
      `The manifest adds ${names.length === 1 ? "a new optional group" : "new optional groups"}: ${names.join(", ")}. The server owner's defaults have been applied. You can change this on the modpack card.`,
  },
  offlineAskTitle: "Couldn't connect to the modpack server",
  launchPrevious: "Play with last synced files",
  enableRestrictedAndUpdate: "Turn on and update",
  unsubscribeAndDisable: "Unsubscribe and disable modpack mods",
  notesTitle: "Release notes from the server owner",
  notesExpand: "Show more",
  notesCollapse: "Show less",
} satisfies Copy<typeof zh.SIGNED_SYNC_NOTICE_COPY>;
