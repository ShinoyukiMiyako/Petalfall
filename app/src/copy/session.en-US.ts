// 启动会话文案的英文译表。

import { formatBytes, formatElapsed, formatRelative, formatSpeed } from "../domain/format";
import type { BaseBlockingActivity } from "../domain/types";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.en-US";
import { BASE_ACTIVITY_LABEL } from "./instance-state.en-US";
import type * as zh from "./session.zh-CN";

const files = (count: number) => (count === 1 ? "1 file" : `${count} files`);

// ---------------------------------------------------------------- 启动会话

export const PHASE_LABEL = {
  preparing: "Preparing",
  downloading: "Downloading",
  launching: "Starting",
  running: "Playing",
  failed: "Launch failed",
  crashed: "Crashed",
} satisfies Copy<typeof zh.PHASE_LABEL>;

export const STOPPED_LABEL = {
  cancelled: "Launch canceled",
  exited: "Game ended",
  killed: "Game ended",
} satisfies Copy<typeof zh.STOPPED_LABEL>;

export const LAUNCH_STAGES = [
  "Verifying account",
  "Checking Java",
  "Verifying game files",
  "Checking libraries",
  "Downloading files",
  "Extracting native libraries",
  "Building launch arguments",
  "Starting the game process",
  "Game running",
] as const satisfies Copy<typeof zh.LAUNCH_STAGES>;

const RUNNING_LABEL = "Running for";

export const SESSION_COPY = {
  downloadProgress: (done: number, total: number, speedBps: number) => `${done}/${total} · ${formatSpeed(speedBps)}`,
  countingFiles: "Counting missing files…",
  running: (elapsedMs: number) => `${RUNNING_LABEL} ${formatElapsed(elapsedMs)}`,
  runningLabel: RUNNING_LABEL,
  cancelledDetail: "Downloaded files are kept",
  played: (minutes: number) => {
    if (minutes < 1) return "Played for less than a minute";
    const whole = Math.floor(minutes);
    return whole === 1 ? "Played for 1 minute" : `Played for ${whole} minutes`;
  },
  noClue: "No known cause found",
  noDownload: "Nothing to download",
  stageWarnings: (count: number) => (count === 1 ? "1 warning" : `${count} warnings`),
  stopping: "Stopping…",
} satisfies Copy<typeof zh.SESSION_COPY>;

export const LAUNCH_COPY = {
  launch: "Play",
  launchShort: "Play",
  relaunch: "Relaunch",
  repairAndLaunch: "Repair and play",
  cancel: "Cancel launch",
  stopGame: "Stop game",
  viewCrash: "View diagnosis",
  dismiss: "Dismiss",
  crashedTitle: "Game crashed",
  failedTitle: "Launch failed",
  runningTitle: (elapsedMs: number) => `Playing · ${formatElapsed(elapsedMs)}`,
  queuedTitle: "Waiting to install",
  queuedDetail: (position: number) => `Queued · #${position} in line`,
  installingTitle: (pct: string) => `Installing ${pct}`,
  updatingTitle: (pct: string) => `Updating modpack ${pct}`,
  rollingBackTitle: (pct: string) => `Rolling back modpack ${pct}`,
  restoringConfigTitle: (pct: string) => `Restoring config files ${pct}`,
  processingTitle: (pct: string) => `Processing modpack ${pct}`,
  pausedTitle: (pct: string) => `Paused ${pct}`,
  savesBusy: "Can't launch while worlds are being processed",
  moving: "Can't launch while this instance is being moved to another game directory",
  cloning: "Can't launch while this instance is being duplicated",
  needsRepair: "This instance needs to be repaired first",
  stillInstalling: "This instance is still being installed",
  group: (name: string) => `Play “${name}”`,
  baseBusy: (base: string, activity: BaseBlockingActivity) => `Can't launch while “${base}”, which this instance depends on, is ${BASE_ACTIVITY_LABEL[activity]}`,
} satisfies Copy<typeof zh.LAUNCH_COPY>;

export const ADMISSION_REASON = {
  loading: (by: string) => `Can't launch another instance while “${by}” is starting`,
  working_dir: (by: string) => `“${by}” is running and shares a game directory with this instance. Turn on version isolation for one of them to run both at the same time`,
} satisfies Copy<typeof zh.ADMISSION_REASON>;

export const AVATAR_LINE = {
  ready: (lastPlayedAt: number | null, now: number) => (lastPlayedAt === null ? formatRelative(null) : `Last played ${formatRelative(lastPlayedAt, now)}`),
  loading: (phase: "preparing" | "downloading" | "launching", pct: string) => `${PHASE_LABEL[phase]} · ${pct}`,
  running: (elapsedMs: number) => `Playing · ${formatElapsed(elapsedMs)}`,
  failed: "Launch failed. Click for details",
  crashed: "Crashed. Click to view the diagnosis",
  queued: (position: number) => `Waiting to install · #${position} in line`,
  installing: (pct: string) => `Installing · ${pct}`,
  updating: (pct: string) => `Updating modpack · ${pct}`,
  rollingBack: (pct: string) => `Rolling back modpack · ${pct}`,
  restoringConfig: (pct: string) => `Restoring config files · ${pct}`,
  processing: (pct: string) => `Processing modpack · ${pct}`,
  paused: (pct: string) => `Paused · ${pct}`,
  broken: "Needs repair",
  brokenReimport: "The modpack import didn't finish. Import it again",
  brokenUnrepairable: "Files are incomplete and can't be repaired",
  brokenUnreadable: "Couldn't read the version JSON",
  playUnknown: "Couldn't read the last played time",
} satisfies Copy<typeof zh.AVATAR_LINE>;

export const SENTENCE_END = "." satisfies Copy<typeof zh.SENTENCE_END>;

// ---------------------------------------------------------------- 启动失败

export const APP_NOT_APPROVED = {
  title: "Sign-in app not approved",
  body: `The Microsoft app (client_id) that ${APP_NAME_EN} uses isn't approved for Minecraft services. Your account and network aren't the cause. You can switch to an approved client_id in Settings > ${SETTINGS_SECTION_LABEL.general} > Advanced.`,
  toastBody: `The Microsoft app (client_id) that ${APP_NAME_EN} uses isn't approved for Minecraft services. Your account and network aren't the cause. You can switch to an approved client_id in Settings > ${SETTINGS_SECTION_LABEL.general} > Advanced`,
  fixLabel: "Open Settings",
} satisfies Copy<typeof zh.APP_NOT_APPROVED>;

export const MSA_CLIENT_ID_MISSING = {
  title: "Microsoft sign-in not included",
  body: `This version of ${APP_NAME_EN} doesn't include a Microsoft app client_id, like all self-built versions and forks. To sign in, register an app, get it approved, and enter its client_id in Settings > ${SETTINGS_SECTION_LABEL.general} > Advanced.`,
  toastBody: `This version of ${APP_NAME_EN} doesn't include a Microsoft app client_id, like all self-built versions and forks. To sign in, register an app, get it approved, and enter its client_id in Settings > ${SETTINGS_SECTION_LABEL.general} > Advanced`,
  reason: "This version doesn't include Microsoft sign-in. Enter a client_id in Settings to use it",
  onboardingReason: "This version doesn't include Microsoft sign-in. Finish the setup wizard first, then enter a client_id in Settings",
  fixLabel: "Open Settings",
} satisfies Copy<typeof zh.MSA_CLIENT_ID_MISSING>;

export const FIX_LABEL = {
  downloadJava: (major: number) => `Download Java ${major}`,
  pickJava: "Choose Java",
  autoJava: "Select automatically",
  autoJavaNamed: "Select Java automatically",
  autoDefaultJava: "Reset default Java",
  relogin: "Sign in again",
  retry: "Retry",
  offlineOnce: "Play singleplayer offline",
  openGameDir: "Open game directory",
  repair: "Repair instance",
  openLogs: "Full log",
  skipPreLaunchOnce: "Skip this time",
} satisfies Copy<typeof zh.FIX_LABEL>;

export const FAILURE_TOAST_LABEL = {
  auto_java: "Set to automatic",
  auto_default_java: "Reset to automatic",
  reinstall_loader: "Reinstall",
  rename_instance: "Rename",
  change_game_dir: "Change directory",
} satisfies Copy<typeof zh.FAILURE_TOAST_LABEL>;

export const LAUNCH_FAILURE = {
  java_missing: {
    title: (major: number) => `Java ${major} not found`,
    body: (mcVersion: string, major: number) => `Minecraft ${mcVersion} requires Java ${major}, and automatic downloads are off.`,
  },
  java_pinned_missing: {
    global: { title: "Default Java not found", body: (path: string) => `The default Java set in Settings wasn't found: ${path}.` },
    instance: { title: "Selected Java not found", body: (path: string) => `The Java selected in the instance settings wasn't found: ${path}.` },
  },
  java_too_old: {
    title: (current: number, mcVersion: string) => `Java ${current} can't run ${mcVersion}`,
    globalBody: (mcVersion: string, major: number, current: number) => `Minecraft ${mcVersion} requires Java ${major} or later. The default Java set in Settings is Java ${current}.`,
    instanceBody: (mcVersion: string, major: number) => `Minecraft ${mcVersion} requires Java ${major} or later.`,
  },
  account_relogin: { title: "Sign-in required", body: (account: string) => `The sign-in for ${account} has expired.` },
  account_refresh_network: { title: "Couldn't verify the account", body: "The network connection failed, so the sign-in can't be renewed right now. Connect to the internet and try again." },
  account_service_down: {
    microsoft: { title: "Microsoft sign-in is temporarily unavailable", body: (account: string) => `The Microsoft sign-in service is having problems. This has nothing to do with the account ${account}. Try again later.` },
    other: { title: "Sign-in is temporarily unavailable", body: (account: string) => `The sign-in service is having problems. This has nothing to do with the account ${account}. Try again later.` },
  },
  files_offline: {
    title: "Go online to download missing files",
    body: (count: number) => `${count === 1 ? "1 file is" : `${count} files are`} still missing, and there is no internet connection.`,
  },
  files_failed: {
    title: (count: number) => `${files(count)} failed to download`,
    body: (reason: string) => `All download sources have been tried. ${reason}`,
    inUseBody: (reason: string) => `All download sources have been tried. ${reason} Another running game may be using the files. Stop the other games, then try again.`,
  },
  natives_in_use: {
    title: "Native libraries in use by another game",
    body: (holder: string) => `“${holder}” is running and uses the same native libraries as this instance. This launch needs to update some of those files. Stop “${holder}” first, then launch again.`,
  },
  disk_full: { title: "Not enough disk space", body: (drive: string, neededBytes: number) => `${drive} needs ${formatBytes(neededBytes)} more free space.` },
  version_broken: {
    title: "Version files incomplete",
    noMainClass: "The launch entry point (mainClass) wasn't found. The version JSON may not have been merged correctly.",
    unreadable: "The version JSON can't be parsed. The file may be damaged or modified.",
  },
  loader_library_missing: { title: "Loader files missing" },
  path_unsupported: {
    title: "Path contains characters Java can't read",
    body: (char: string, path: string) => `“${char}” isn't in this computer's system encoding, so Java can't read ${path}. Rename the instance or use a different game directory to avoid this character.`,
  },
  spawn_failed: { title: "Couldn't start the game process", body: (message: string) => `${message}.` },
  pre_launch_failed: {
    title: "Pre-launch command failed",
    body: (exitCode: number) => `The pre-launch command exited with code ${exitCode}. The launch was stopped.`,
    notRun: "The pre-launch command couldn't run. The launch was stopped.",
  },
} satisfies Copy<typeof zh.LAUNCH_FAILURE>;

// ---------------------------------------------------------------- 启动提醒

export const LAUNCH_WARNING_ACTION_LABEL = {
  change_game_dir: "Change game directory",
  rename_instance: "Rename instance",
  manage_accounts: "Manage accounts",
  global_settings: "Global settings",
  open_mods: "View mods",
  repair_instance: "Download missing files",
} satisfies Copy<typeof zh.LAUNCH_WARNING_ACTION_LABEL>;

export const LAUNCH_WARNING_TEXT = {
  game_path: {
    title: "Game directory has non-English or special characters",
    body: "This game version may not be able to read files in a path like this. Switch to a path with English characters only, then try again.",
  },
  instance_name: {
    title: "Instance name has non-English or special characters",
    body: "The instance folder has the same name as the instance, and this game version may not be able to read files in a path like this. Rename the instance using English characters only, then try again.",
  },
  onedrive_folder: {
    title: "Game directory is in OneDrive",
    body: "While syncing, OneDrive can lock or replace files that are being read or written, so worlds and mods may not load completely. Switch to a game directory outside OneDrive.",
  },
  icloud_folder: {
    title: "Game directory is in iCloud",
    body: "While syncing, iCloud can lock or replace files that are being read or written, so worlds and mods may not load completely. Switch to a game directory outside iCloud.",
  },
  mod_missing_dependency: {
    title: "Missing dependencies",
    body: "Some mods need dependencies that aren't installed or are disabled, so the game may fail to start. The launch log and the Mods tab list what's missing.",
  },
  mod_dependency_version: {
    title: "Dependency version mismatch",
    body: "Some mods require a different version of a dependency than the one installed, so the game may fail to start. Update those dependencies on the Mods tab.",
  },
  mod_duplicate: {
    title: "Duplicate mods",
    body: "The same mod is installed more than once, so the game may fail to start. Remove the extra files on the Mods tab.",
  },
  long_player_name: {
    title: "Player name is longer than 16 characters",
    body: "Minecraft 1.20.3 and later can't open worlds or join servers with this name. Change it to 16 characters or fewer on the skin site.",
  },
  player_name_chars: {
    title: "Player name has spaces or non-ASCII characters",
    body: "Minecraft 1.20.2 and 1.20.3 can't open worlds or join servers with this name. Use a name with only English letters, digits, and underscores: for an offline account, create a new account; for an authlib-injector account, change the name on the skin site.",
  },
  assets_incomplete: {
    title: "Some asset files weren't downloaded",
    body: "A few asset files couldn't be downloaded, so some sounds or languages may be missing in the game. The next launch will try to download them again, or you can do it now.",
  },
  jvm_memory_unit: {
    title: "Invalid memory value in JVM arguments",
    body: "The number after -Xmx or -Xms can only be followed by k, m, g, or t, for example -Xmx4g.",
  },
  jvm_min_over_max: {
    title: "Minimum memory is higher than maximum memory",
    body: "In the JVM arguments, -Xms is higher than -Xmx, so Java will refuse to start.",
  },
  jvm_max_too_low: {
    title: "Maximum memory is below 512 MB",
    body: "The game probably won't make it to the main menu. Raise -Xmx, or remove it and use the memory setting instead.",
  },
  auto_memory_short: {
    title: "Automatically allocated memory may not be enough",
    body: "This instance is expected to need more memory than this computer can allocate, or less memory was free at launch than was allocated. The game may stutter or crash when memory runs low. Close some programs or use fewer mods. If you use 32-bit Java, switch to 64-bit.",
  },
} satisfies Copy<typeof zh.LAUNCH_WARNING_TEXT>;

export const JVM_WARNING_PLACED = {
  global: (body) => `${body} The problem is in the additional JVM arguments in Settings > ${SETTINGS_SECTION_LABEL.game}.`,
  both: (body) => `${body} Check the JVM arguments in the instance settings and in Settings > ${SETTINGS_SECTION_LABEL.game}.`,
} satisfies Copy<typeof zh.JVM_WARNING_PLACED>;
