// 「从其他启动器导入」弹窗文案的英文译表。

import { FOREIGN_LAUNCHER_LABEL } from "../../copy/common";
import { OFFICIAL_LAUNCHER_NAME as official } from "../../copy/common.en-US";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./import-launcher-copy.zh-CN";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "Import from another launcher",

  readSettingsHint: "Version settings saved by PCL or HMCL in the current game directory can be read here.",
  readSettings: "Read version settings…",
  pickFolder: "Choose folder…",
  pickFailed: "Couldn't open the folder picker",
  readingFolder: (path: string) => `Reading ${path}…`,
  folderEmpty: "No instances in this folder",
  gameDirTitle: "This folder is another launcher's game directory",
  gameDirBody: (path: string) => `Switch to or add ${path} in “Game directory”, and its versions will appear as instances without importing.`,
  currentGameDirTitle: `This folder is already ${APP_NAME_EN}'s current game directory`,
  currentGameDirBody: "Its versions already appear in the Library, so there's nothing to import.",
  addedGameDirTitle: `This folder is already one of ${APP_NAME_EN}'s game directories`,
  addedGameDirBody: (path: string) => `Switch to ${path} in “Game directory”, and its versions will appear as instances without importing.`,
  goGameDir: "Go to Game directory",
  scanningLabel: "Looking for instances from other launchers",
  retry: "Retry",
  emptyTitle: "No instances to import",
  emptyBody: `No ${prism}, ${multimc}, ${modrinthApp}, ${curseforge}, or ${official} instances were found in the default locations. Choose another launcher's folder or an instance folder.`,
  instancesLabel: (launcher: string) => `Instances in ${launcher}`,
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "Some components skipped",
  /** 原因自己就是完整的一句（Couldn't parse …；导入不了的只有原因那一段，如 The loader … isn't supported），不再加前缀。 */
  broken: (reason: string) => reason,

  profilesHint: "Select the installations to import. Each installation becomes a separate instance.",
  profileTitle: { latest_release: "Latest release", latest_snapshot: "Latest snapshot", custom: "Unnamed installation" },
  profileMeta: (mcVersion: string, loader: string, folder: string) => `${mcVersion} · ${loader} · ${folder}`,
  defaultFolder: "Default game folder",
  next: "Next",

  name: "Name",
  files: (files: number, bytes: number) => `${files === 1 ? "1 file" : `${formatCount(files)} files`} (${formatBytes(bytes)}) will be copied`,
  links: (n: number) => (n === 1 ? "1 link won't be copied" : `${n} links won't be copied`),
  showLinks: "Show",
  hideLinks: "Hide",
  linksLabel: "Links that won't be copied",
  noSettings: "No launch settings to migrate. The new instance will use the global settings",
  migrated: "These settings will be migrated too",
  ignored: "These settings won't be migrated",
  ignoredLine: (key: string, reason: string) => `${key}: ${reason}`,
  unsupported: "These components won't be imported",
  unsupportedList: (names: readonly string[]) => names.join(", "),
  keepSource: "The files are copied. The original instance in the other launcher stays as it is.",
  previewFailed: "Couldn't read this instance",

  sharedNote: "When several installations share a game folder, its worlds are imported only with the most recently played one. Mods, resource packs, and settings are copied to every instance.",
  gameFolder: (path: string) => `Game folder: ${path}`,
  savesHere: (others: readonly string[]) => `Shares its game folder with ${others.map((n) => `“${n}”`).join(", ")}. The worlds are imported with this instance`,
  savesElsewhere: (owner: string) => `The worlds are imported with “${owner}”, not with this instance`,
  latest: (snapshot: boolean, version: string) => `This installation uses the ${snapshot ? "latest snapshot" : "latest release"} and will be imported as ${version}`,
  keepProfiles: `The files in the game folders are copied. The installations in the ${official} and their files stay as they are.`,

  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "On" : "Off"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "Back",
  submit: "Import as new instance",
  batchFootNote: (launcher: string, n: number) => `${launcher} · ${n === 1 ? "1 installation" : `${n} installations`}`,
  submitMany: (n: number) => `Import as ${n} instances`,
  started: (name: string) => `Started importing “${name}”`,
  startedMany: (n: number) => `Started importing ${n} instances`,
  startedBody: "See Downloads for progress",
  offline: "No network connection",
  offlineBody: "Importing requires downloading the game and the loader. Import once the network is back",
} satisfies Copy<typeof zh.IMPORT_LAUNCHER_COPY>;
