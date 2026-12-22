// 实例库页面文案的英文译表。

import { LOADER_NAME } from "../../copy/common";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { sentence } from "../../copy/session";
import { formatCount, formatPlaytime } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

const instances = (count: number) => (count === 1 ? "1 instance" : `${count} instances`);

export const LIBRARY_COPY = {
  subtitle: (count: number, pinned: number | null, minutes: number | null) =>
    [instances(count), ...(pinned === null ? [] : [`${pinned} pinned`]), minutes === null ? "total playtime unavailable" : `${formatPlaytime(minutes)} played`].join(" · "),
  subtitleEmpty: "No instances yet",
  importModpack: "Import modpack",
  settingsAvailable: (count: number) => `PCL or HMCL settings, such as memory and Java, are available for ${formatCount(count)} ${count === 1 ? "instance" : "instances"} in this directory.`,
  reviewSettings: "Review and import",
  dismissSettings: "Dismiss",
  importLauncher: "Import from launcher",
  create: "New instance",

  filterLabel: "Filter by loader",
  filterAll: "All",
  searchPlaceholder: "Name or version",
  sortLabel: "Sort by",
  sort: { recent: "Last played", name: "Name", playtime: "Playtime" },
  directoryLabel: "Game directory",
  dirVersions: (count: number) => (count === 1 ? "1 version" : `${count} versions`),
  dirVersionsUnknown: "Couldn't read the number of versions",

  repairTitle: (count: number) => `${instances(count)} ${count === 1 ? "needs" : "need"} repair`,
  partlyRepairableTitle: (count: number, repairable: number) => `${instances(count)} can't be launched, ${repairable} can be repaired`,
  unrepairableTitle: (count: number) => `${instances(count)} can't be repaired by downloading missing files`,
  unreadableTitle: (count: number) => `${instances(count)} can't be launched for now`,
  mixedTitle: (count: number) => `${instances(count)} can't be launched`,
  repairOne: "Repair now",
  repairAll: "Repair all",
  showRepairDetails: "Show details",
  hideRepairDetails: "Hide details",

  current: "Current",
  signedPackTag: "Self-hosted",
  openCard: (name: string) => `Open “${name}”`,
  packHint: (hint: string) => `${PACK_CHECK_COPY.hintLabel}: ${hint}`,
  moreLabel: (name: string) => `More actions for “${name}”`,
  noDescription: "Custom instance, no description",
  signedNoDescription: "Server modpack, no description",
  statsLabel: "Play stats",
  lastPlayed: "Last played",
  playtime: "Total playtime",
  playUnknown: "Unavailable",
  modCount: "Mods",
  worldCount: "Worlds",

  pin: (name: string) => `Pin “${name}” to the sidebar`,
  unpin: (name: string) => `Unpin “${name}” from the sidebar`,
  pinned: (name: string) => `Pinned “${name}” to the sidebar`,
  unpinned: (name: string) => `Unpinned “${name}” from the sidebar`,

  menu: {
    exportModpack: "Export modpack…",
    open: "Open details",
    select: "Set as current instance",
    selected: "Already the current instance",
    pin: "Pin to sidebar",
    unpin: "Unpin from sidebar",
    pinFull: "The sidebar can hold up to 5 pinned instances",
    openFolder: "Open instance folder",
    move: "Move to another game directory…",
    mods: "Manage mods",
    settings: "Instance settings",
    logs: "Logs and history",
    crash: "Crash diagnosis",
    crashActive: "Crashed last time",
    remove: "Delete instance",
  },

  card: {
    checking: "Checking",
    skipCheck: "Skip",
    stop: "Stop",
    crashed: "Crashed",
    failed: "Failed",
    defaultJava: "Set to automatic",
    playOffline: "Play offline",
    openDirectory: "Open directory",
    reimport: "Reimport",
  },

  createTileTitle: "New instance",
  createTileBody: "Choose a version, loader, and cover. New instances are pinned to the sidebar automatically",

  emptyTitle: "The Library is empty",
  emptyBody: "Create an instance by choosing a version, loader, and cover, or import a modpack from Discover as an instance.",
  emptyAction: "Browse modpacks in Discover",

  noMatchTitle: "No matching instances",
  noMatchQuery: (query: string, loader: LoaderKind | null) => `No ${loader === null ? "" : `${LOADER_NAME[loader]} `}instances match “${query}”.`,
  noMatchLoader: (loader: LoaderKind) => `No ${LOADER_NAME[loader]} instances yet.`,
  clearFilter: "Clear filters",

  loadErrorTitle: "Couldn't load the instance list",
  retry: "Retry",
  openGameDir: "Open game directory",
  blockedTitle: "Couldn't open this game directory",
  changeGameDir: "Change game directory",

  gridLabel: "Instances",
  loadingLabel: "Loading the instance list",
} satisfies Copy<typeof zh.LIBRARY_COPY>;

export const REPAIR_BODY_COPY = {
  // 类名在前、个数在后：写成「2 with …」的整句在最窄的窗口里三类排不进一行
  kind: {
    repairable: "Missing files",
    lost: "No valid version JSON",
    unreadable: "Unreadable version JSON",
  },
  summary: (parts: readonly { count: number; kind: string }[]) => parts.map(({ count, kind }) => `${kind}: ${count}`).join(" · "),
  summaryOne: (name: string, kind: string) => `“${name}”: ${kind}`,

  repairable: "Game files are missing. This instance can be launched once they're downloaded.",
  unrepairable: (reason: string) => sentence(`Can't be repaired by downloading missing files: ${reason}`),
  unreadable: (reason: string, hint: string) => `Can't be launched for now: ${sentence(reason)} ${hint}`,
} satisfies Copy<typeof zh.REPAIR_BODY_COPY>;
