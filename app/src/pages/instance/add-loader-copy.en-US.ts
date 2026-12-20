// 为原版实例安装加载器弹窗文案的英文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./add-loader-copy.zh-CN";

export const ADD_LOADER_COPY = {
  title: "Install loader",
  subtitle: (name, mcVersion) => `“${name}” · Game version ${mcVersion}`,
  action: "Install loader",
  versionUnknown: "This instance's game version can't be identified",
  installing: (pct) => `Installing loader ${pct}`,

  loader: "Loader",
  loaderVersion: "Loader version",
  loaderUnsupported: "Doesn't support this game version",

  onCopy: "Install on a copy",
  onCopyHint: "Duplicates this instance first, then installs the loader on the copy. The original stays unchanged.",

  worldsHint:
    "After the loader is installed, this instance uses its own folder and no longer shares worlds with other instances. Select the worlds to copy into this instance. The original worlds in the game directory stay unchanged.",
  worldsHintCopy:
    "The copy uses its own folder and doesn't share worlds with other instances. Select the worlds to copy into it. The original worlds in the game directory stay unchanged.",
  noWorlds: "There are no worlds in the game directory yet.",
  carriedSettings: "Game options (key binds, render distance, and more), the server list, and OptiFine settings are copied as well.",
  notCarried: "Mods, resource packs, shader packs, and config files in the shared folder won't be copied.",
  worldsError: (reason) => `Couldn't load the worlds: ${reason}`,
  backup: (count, bytes) =>
    count === 0
      ? "This instance has no worlds yet, so nothing needs to be backed up."
      : `${count === 1 ? "1 world" : `${count} worlds`} (about ${formatBytes(bytes)}) will be backed up before the loader is installed.`,
  backupPending: "Every world will be backed up before the loader is installed.",
  modpack: "After the loader is installed, this instance can no longer be updated as a modpack.",

  checking: "Checking…",
  checkError: (reason) => `Check failed: ${reason}`,
  blockedTitle: "Can't install a loader right now",
  retry: "Retry",

  cancel: "Cancel",
  confirm: "Install",
  needLoader: "Select a loader",
  loadingVersions: "Loading the loader versions",
  versionsFailed: "Couldn't load the loader versions. Retry before installing",
  checkingReason: "Checking",
  checkFailedReason: "The check failed. Retry before installing",
  worldsLoadingReason: "Loading the worlds",
  worldsFailedReason: "Couldn't load the worlds. Retry before installing",
} satisfies Copy<typeof zh.ADD_LOADER_COPY>;
