// 启动器更新文案的英文译表，与 updater.zh-CN.ts 同形；各条在哪里用、为什么这么写见那一份。

import { formatBytes } from "../domain/format";
import type { UpdateChannel } from "../ipc/system";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { updateChannelLabel } from "./common";
import type * as zh from "./updater.zh-CN";

// 拼进字符串条目的通道名直接写出来，与 common 的英文叫法一致：字符串在加载时就拼好，而译表覆盖测试在简体界面下加载这一份，
// 从 common 的选择器取会拼进中文叫法。函数条目调用时才取，照旧经 updateChannelLabel
const PREVIEW = "Preview";
const BETA = "Beta";
const STABLE = "Stable";

const L = updateChannelLabel;

/** 已下载或正在下载的那一版。 */
const packageName = (version: string, versionChannel: UpdateChannel | null) => (versionChannel === null ? version : `${L(versionChannel)} ${version}`);

export const SOURCE_OWN_REASON = {
  stalled: "The download made no progress for too long, so it was stopped",
  overHardLimit: (limit: number) => `The download exceeded the ${formatBytes(limit)} limit for update packages, so it was stopped`,
  overDeclaredSize: (limit: number) => `The download exceeded the ${formatBytes(limit)} stated in the update manifest, so it was stopped`,
  urlRejected: (url: string, reason: string) => `The download address in the update manifest (${url}) was rejected: ${reason}`,
} satisfies Copy<typeof zh.SOURCE_OWN_REASON>;

export const URL_REJECTION = {
  not_https: "it doesn't use HTTPS",
  host_not_allowed: "its host isn't allowed",
  has_port: "it includes a port",
  has_credentials: "it includes user credentials",
  not_repo_release: "it's on GitHub but isn't a file released by this project",
} satisfies Copy<typeof zh.URL_REJECTION>;

export const UPDATE_COPY = {
  cardTitle: `${APP_NAME_EN} updates`,
  autoCheck: "Check for updates automatically",
  autoCheckDesc: `Checks once when ${APP_NAME_EN} starts, then every 12 hours`,
  current: (v: string) => `Current version ${v}`,
  autoOn: "Automatic checks at startup are on",
  autoOff: "Automatic checks are off",
  check: "Check for updates",
  checking: "Checking…",
  upToDate: "Up to date",
  checkedAgo: (relative: string) => `Last checked: ${relative}`,
  available: (v: string) => `Update available: ${v}`,
  publishedAt: (date: string) => `Released ${date}`,
  skipped: "You skipped this version",
  view: "View update",
  downloadingPct: (v: string, pct: string) => `Downloading ${v} · ${pct}`,
  downloading: (v: string) => `Downloading ${v}`,
  progress: (done: string, total: string) => `${done} / ${total}`,
  sourceSwitched: (index: number, count: number) => `Switched to a backup download source (${index + 1}/${count})`,
  viewProgress: "View progress",
  ready: (v: string) => `${v} is downloaded and ready to install`,
  readySub: `${APP_NAME_EN} will close briefly during installation`,
  restartInstall: "Restart and install",
  installOnExitCard: (v: string) => `${v} will be installed when ${APP_NAME_EN} closes`,
  installNow: "Install now",
  checkFailed: "Couldn't check for updates",
  networkFailed: {
    connect: "Couldn't connect to the update server",
    timeout: "The update server didn't respond",
  },
  retry: "Retry",
  unsupported: "Automatic updates aren't supported in this environment",
  unsupportedSub: {
    debug_build: "Development and debug builds don't check for updates",
    missing_pubkey: "This version has no public key for verifying update packages, so it doesn't check for updates",
    signed_version_not_required: "This version doesn't require update signatures to include the version number and can't stop an update from being swapped for an older version, so it doesn't check for updates",
    downgrades_allowed: "This version's update settings allow installing the same or an older version and can't stop an update from being swapped for an older version, so it doesn't check for updates",
    unknown_channel: "The version number doesn't identify a release channel and the update source is unknown, so this version doesn't check for updates",
    pubkey_mismatch: "The public key in this version doesn't match its release channel and can't verify update packages, so it doesn't check for updates",
  },
  installingCard: "Starting the installer…",
  installerMissed: "The installer didn't start. Security software may have blocked it",
  installerMissedSub: (v: string) => `The installer couldn't run during the last update to ${v}, so the update wasn't installed. Please download the installer from the releases page and run it.`,
  manualDownload: "Download manually",
  manualDownloadFailed: "Couldn't open the releases page",
  installerMissedFailed: "Couldn't read the result of the last update",
  channelTitle: "Update channel",
  channelDesc: "Updates come from the selected channel. If you choose a more stable channel, the current version stays until that channel releases a newer one.",
  channelOptionDesc: {
    dev: "A new version after every change. Gets new features first and is the most likely to have problems",
    beta: `Versions picked from ${PREVIEW} after some time in use. More stable, updated less often`,
    stable: `${BETA} versions in which no further problems were found. The most stable, updated least often`,
  },
  packageChannelTag: "Installed",
  notPublished: `${STABLE} hasn't been released yet`,
  notPublishedSub: "You won't get any updates until it is",
  waiting: (preference: UpdateChannel) => `No ${updateChannelLabel(preference)} version to update to yet`,
  waitingSub: (core: string, packageChannel: UpdateChannel) => `Waiting for the release of ${STABLE} ${core}. Until then, you won't get ${updateChannelLabel(packageChannel)} updates`,
  sourceStale: (channel: UpdateChannel) => `The ${updateChannelLabel(channel)} update source isn't in sync yet`,
  sourceStaleSub: "It returned an older version than this computer has already received. Try again later",
  fromChannel: (channel: UpdateChannel) => `${updateChannelLabel(channel)} version`,
  nothingInstallable: "No new version can be installed right now",
  discarded: (reason: string) => `${reason}, so it was discarded`,
  panelTitle: (v: string) => `Update to ${v}`,
  panelSubtitle: (current: string, date: string | null) => (date === null ? `Current version ${current}` : `Current version ${current} · Released ${date}`),
  notesTitle: "What's new",
  notesEmpty: "This version has no release notes",
  installNote: `${APP_NAME_EN} will close briefly during installation and reopen automatically when it's done.`,
  skip: "Skip this version",
  later: "Later",
  download: "Download update",
  background: "Download in background",
  cancelDownload: "Cancel download",
  readyNote: "The new version has been downloaded.",
  gameRunning: `The game is running. Installing will close ${APP_NAME_EN} and interrupt the game log and crash diagnosis. Stop the game before installing.`,
  gameRunningReason: "The game is running. Stop it before installing",
  installOnExit: "Install on exit",
  installOnExitNote: (v: string) => `${v} will be installed automatically when ${APP_NAME_EN} closes.`,
  switchToNow: "Install now instead",
  close: "Close",
  installing: "Starting the installer…",
  downloadFailed: "Download failed",
  downloadFailedBecause: (reason: string) => `Download failed: ${reason}`,
  downloadNetworkFailed: {
    connect: "couldn't connect to the update server",
    timeout: "the update server didn't respond",
  },
  allSourcesFailed: {
    connect: "every download source was unreachable or didn't respond",
    timeout: "none of the download sources responded",
  },
  sourcesFailed: (tried: number) => `tried ${tried} download sources, but none could complete the download`,
  sourceFailure: (source: string, message: string) => `${source}: ${message}`,
  signatureInvalid: "the update package failed signature verification, so it was discarded and won't be installed",
  channelNoteSwitches: (channel: UpdateChannel) => `This is a ${updateChannelLabel(channel)} version. Installing it will switch you to ${updateChannelLabel(channel)}.`,
  channelNoteKeeps: (channel: UpdateChannel, preference: UpdateChannel) => `This is a ${updateChannelLabel(channel)} version. After installing it, you'll still get ${updateChannelLabel(preference)} updates.`,
  channelNoteSwitchesDiscarded: (channel: UpdateChannel) => `This is a ${updateChannelLabel(channel)} version. It wasn't installed, so you haven't been switched to ${updateChannelLabel(channel)}.`,
  channelNoteKeepsDiscarded: (channel: UpdateChannel, preference: UpdateChannel) => `This is a ${updateChannelLabel(channel)} version. It wasn't installed, and you'll still get ${updateChannelLabel(preference)} updates.`,
  installFailed: "Couldn't install the update",
  installOnExitFailed: "Couldn't set the update to install on exit",
  cancelFailed: "Couldn't cancel the download",
  skipFailed: "Couldn't skip this version",
  downloadStartFailed: "Couldn't start downloading the update",
  checkStartFailed: "Couldn't check for updates",
  openPanelFailed: "Couldn't open the update panel",
  offlineReason: "Requires an internet connection",
  switchRowTitle: (target: UpdateChannel) => `Switch to ${L(target)} now`,
  switchAction: (target: UpdateChannel) => `Switch to ${L(target)}…`,
  switchChangeBack: (pkg: UpdateChannel) => `Change to ${L(pkg)}`,
  switchJudging: (target: UpdateChannel) => `Getting the current ${L(target)} version…`,
  switchRowDesc: {
    ready: (target: UpdateChannel, v: string, current: string) => `Installs ${L(target)} ${v}, which is older than the installed ${current}. Your accounts and game files will be kept.`,
    unknown: (target: UpdateChannel) => `Installs the latest ${L(target)} version, which is older than the installed one. Your accounts and game files will be kept.`,
    checkFailed: (target: UpdateChannel) => `The last check couldn't get the current ${L(target)} version.`,
    notPublishedStable: `${STABLE} hasn't been released yet. You can switch once it is.`,
    notPublished: (target: UpdateChannel) => `There's no ${L(target)} version to switch to right now.`,
    belowFloor: (target: UpdateChannel) => `The ${L(target)} update source isn't in sync yet. Try again later.`,
    targetUnsupported: (target: UpdateChannel, v: string) => `The current ${L(target)} version, ${v}, doesn't support switching directly. You'll have to wait for the next ${L(target)} version.`,
    dataTooNew: (target: UpdateChannel, v: string, pkg: UpdateChannel) => `${L(target)} ${v} can't read the data on this computer, so you can't switch right now. To keep getting updates, change the update channel to ${L(pkg)}.`,
  },
  switchRowReason: {
    notPublishedStable: `${STABLE} hasn't been released yet`,
    notPublished: (target: UpdateChannel) => `There's no ${L(target)} version to switch to right now`,
    belowFloor: "The update source isn't in sync yet",
    targetUnsupported: "This version doesn't support switching directly",
    checking: "Checking for updates. You can switch once that's done",
  },
  switchAvailable: (target: UpdateChannel, v: string) => `You can switch to ${L(target)} ${v}`,
  switchAvailableSub: "This version is older than the installed one",
  switchView: "View",
  switchDownloadingPct: (target: UpdateChannel, v: string, pct: string) => `Downloading ${L(target)} ${v} · ${pct}`,
  switchDownloading: (target: UpdateChannel, v: string) => `Downloading ${L(target)} ${v}`,
  switchFailed: (target: UpdateChannel, v: string) => `Couldn't switch to ${L(target)} ${v}`,
  switchReady: (target: UpdateChannel, v: string) => `${L(target)} ${v} is downloaded and ready to switch to`,
  switchReadySub: `${APP_NAME_EN} will close briefly while switching`,
  restartSwitch: "Restart and switch",
  switchPanelTitle: (target: UpdateChannel, v: string) => `Switch to ${L(target)} ${v}`,
  switchPanelSubtitle: (pkg: UpdateChannel, current: string, date: string | null) => (date === null ? `Currently on ${L(pkg)} ${current}` : `Currently on ${L(pkg)} ${current} · Released ${date}`),
  switchNotesTitle: "About this version",
  switchConsequence: (pkg: UpdateChannel, target: UpdateChannel) =>
    `This version is older than the installed one. After switching, features added in ${L(pkg)} that aren't in ${L(target)} yet won't be available. Settings added in ${L(pkg)} may return to their defaults once you change settings in ${L(target)}. Your accounts and game files will be kept.`,
  switchInstallNote: `${APP_NAME_EN} will close briefly while switching and reopen automatically when it's done.`,
  switchDownload: "Download this version",
  switchReadyNote: "This version has been downloaded.",
  cancelSwitch: "Cancel switch",
  cancelSwitchFailed: "Couldn't cancel the switch",
  switchRefusal: {
    data_too_new: "This version can't read the data on this computer. It was discarded and won't be installed.",
    target_unsupported: (target: UpdateChannel) => `This version doesn't support switching directly. It was discarded and won't be installed. You'll have to wait for the next ${L(target)} version.`,
    below_floor: (target: UpdateChannel) => `The ${L(target)} update source isn't in sync yet, so nothing was downloaded. Try again later.`,
    target_changed: (target: UpdateChannel) => `The ${L(target)} version has changed, so nothing was downloaded. Close this panel and check again for a version to switch to.`,
  },
  switchInstallFailed: (target: UpdateChannel) => `Couldn't switch to ${L(target)}`,
} satisfies Copy<typeof zh.UPDATE_COPY>;

export const CHANNEL_CONFIRM = {
  title: (channel: UpdateChannel) => `Change the update channel to ${L(channel)}?`,
  cancelsDownload: (channel: UpdateChannel, version: string, versionChannel: UpdateChannel | null) =>
    `The download of ${packageName(version, versionChannel)} will be canceled. After the change, ${APP_NAME_EN} will check for ${L(channel)} updates.`,
  discardsDownloaded: (channel: UpdateChannel, version: string, versionChannel: UpdateChannel | null) =>
    `The downloaded ${packageName(version, versionChannel)} will be discarded. After the change, ${APP_NAME_EN} will check for ${L(channel)} updates.`,
  confirmLabel: (channel: UpdateChannel) => `Change to ${L(channel)}`,
} satisfies Copy<typeof zh.CHANNEL_CONFIRM>;

export const RESTART_CONFIRM = {
  title: "Restart and install the update?",
  switchTitle: (target: UpdateChannel) => `Restart and switch to ${L(target)}?`,
  downloadsBody: (downloads: number) =>
    downloads === 1
      ? "1 download is still in progress. Restarting will interrupt it, and it will have to start over."
      : `${downloads} downloads are still in progress. Restarting will interrupt them, and they will have to start over.`,
  tasksBody: (tasks: number) =>
    tasks === 1
      ? "1 task is still in progress. Restarting will interrupt it, and it will have to start over."
      : `${tasks} tasks are still in progress. Restarting will interrupt them, and they will have to start over.`,
} satisfies Copy<typeof zh.RESTART_CONFIRM>;

export const REFUSAL_REASON = {
  dataTooNew: (version: string) => `${version} can't read the data on this computer`,
  preferenceUnsaved: (channel: UpdateChannel, version: string) => `Couldn't save the update channel, so ${L(channel)} ${version} won't be installed this time`,
} satisfies Copy<typeof zh.REFUSAL_REASON>;

export const UPDATE_FOUND_TOAST = {
  title: (v: string) => `${APP_NAME_EN} ${v} is now available`,
  switchesBody: (channel: UpdateChannel) => `Installing it will switch you to ${updateChannelLabel(channel)}`,
  action: "View",
  rememberFailed: "Couldn't record which version you were notified about",
} satisfies Copy<typeof zh.UPDATE_FOUND_TOAST>;
