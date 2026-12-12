// 「从其他启动器导入」弹窗文案的英文译表。

import { FOREIGN_LAUNCHER_LABEL } from "../../copy/common";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./import-launcher-copy.zh-CN";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "Import from another launcher",

  pickFolder: "Choose folder…",
  pickFailed: "Couldn't open the folder picker",
  readingFolder: (path: string) => `Reading ${path}…`,
  folderEmpty: "No instances in this folder",
  scanningLabel: "Looking for instances from other launchers",
  retry: "Retry",
  emptyTitle: "No instances to import",
  emptyBody: `No ${prism}, ${multimc}, ${modrinthApp}, or ${curseforge} instances were found in the default locations. Choose the folder that contains the other launcher or the instance.`,
  instancesLabel: (launcher: string) => `Instances in ${launcher}`,
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "Some components skipped",
  /** 原因自己就是完整的一句（Couldn't parse …），不再加前缀。 */
  broken: (reason: string) => reason,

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

  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "On" : "Off"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "Back",
  submit: "Import as new instance",
  started: (name: string) => `Started importing “${name}”`,
  startedBody: "See Downloads for progress",
  offline: "No network connection",
  offlineBody: "Importing requires downloading the game and the loader. Import once the network is back",
} satisfies Copy<typeof zh.IMPORT_LAUNCHER_COPY>;
