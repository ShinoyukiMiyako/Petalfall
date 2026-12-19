// 升级游戏版本弹窗文案的英文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./upgrade-copy.zh-CN";

export const UPGRADE_COPY = {
  title: "Upgrade game version",
  subtitle: (name, current) => (current === null ? `“${name}”` : `“${name}” · Current version ${current}`),

  targetLabel: "Target version",
  gameVersion: "Game version",
  loader: "Loader",
  loaderVersion: "Loader version",
  showSnapshots: "Show snapshots",
  currentOption: (id) => `${id} (current)`,
  loaderUnsupported: "Doesn't support the selected game version",
  recommendedOption: (version) => `${version} (recommended)`,
  betaOption: (version) => `${version} (beta)`,
  reading: "Loading…",
  manifestError: (reason) => `Couldn't load the game version list: ${reason}`,
  loaderVersionsError: (reason) => `Couldn't load the loader versions: ${reason}`,
  downgrade: "Downgrading may damage worlds.",

  modeLabel: "Upgrade method",
  onCopy: "Upgrade a copy",
  onCopyHint: "Duplicates this instance first, then upgrades the copy. The original stays unchanged.",
  copyName: "Copy name",
  backup: (count, bytes) =>
    count === 0
      ? "This instance has no worlds yet, so it will be upgraded in place without a backup."
      : `${count === 1 ? "1 world" : `${count} worlds`} (about ${formatBytes(bytes)}) will be backed up first, and then the instance will be upgraded in place.`,
  backupPending: "Every world will be backed up first, and then the instance will be upgraded in place.",
  extras: "Resource packs, shader packs, and data packs aren't updated as part of the upgrade.",
  modpack: "After the upgrade, this instance can no longer be updated as a modpack.",

  worldsLabel: "Worlds",
  worldsHint:
    "After the upgrade, this instance uses its own folder and no longer shares worlds with other instances. Select the worlds to copy into this instance. The original worlds in the game directory stay unchanged.",

  modsLabel: "Mods",
  checking: "Checking available mod versions…",
  previewError: (reason) => `Upgrade check failed: ${reason}`,
  retry: "Retry",
  blockedTitle: "Can't upgrade right now",
  noMods: "This instance has no mods yet.",
  group: {
    migrate: "Will be updated",
    keep: "No change",
    unadapted: "No compatible version",
    unidentified: "Not identified",
    lookup_failed: "Lookup failed",
  },
  groupTitle: (label, count) => `${label} · ${count}`,
  groupHint: {
    keep: "The installed versions work with the target version.",
    unadapted: "No release is available for the target version yet.",
    unidentified: "The source is unknown, so releases for the target version can't be looked up.",
  },
  unverified: "Unverified",
  unverifiedHint: "Versions marked “Unverified” aren't listed on the platform as supporting the target game version and loader.",
  optifineMeta: (mcVersion) => `Install OptiFine for ${mcVersion} separately`,
  disabledTag: "Disabled",
  versionChange: (from, to) => (from === null ? `Update to ${to}` : `${from} → ${to}`),
  choice: { update: "Update", disable: "Disable", keep: "Keep" },
  choiceLabel: (name) => `What to do with “${name}”`,

  cancel: "Cancel",
  confirm: "Upgrade",
  needVersion: "Select a game version",
  needLoader: "Select a loader",
  loadingLoaderVersions: "Loading the loader versions",
  loaderVersionsFailed: "Couldn't load the loader versions. Retry before upgrading",
  noLoaderVersions: (loader, mcVersion) => `No ${loader} version is available for ${mcVersion} yet`,
  checkingReason: "Checking the upgrade",
  previewFailedReason: "The upgrade check failed. Retry before upgrading",
  worldsLoadingReason: "Loading the worlds",
  worldsFailedReason: "Couldn't load the worlds. Retry before upgrading",
} satisfies Copy<typeof zh.UPGRADE_COPY>;
