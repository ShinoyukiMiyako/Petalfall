// 外壳文案的英文译表。

import { updateChannelLabel } from "./common";
import { PAGE_LABEL } from "./common.en-US";
import { MAX_PARALLEL_TASKS } from "../domain/limits";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type { UpdateChannel } from "../ipc/system";
import type * as zh from "./shell.zh-CN";

export const TITLEBAR_COPY = {
  back: "Back (Alt+←)",
  forward: "Forward (Alt+→)",
  crumbSeparator: "/",
  minimize: "Minimize",
  maximize: "Maximize",
  restore: "Restore",
  close: "Close",
  searchLabel: "Search instances, pages, and actions",
  searchPlaceholder: "Search…",
  searchTooltip: "Search (Ctrl+K)",
} satisfies Copy<typeof zh.TITLEBAR_COPY>;

export const ISLAND_COPY = {
  label: (name: string, second: string) => `${name}: ${second}. View details`,
  labelWithOthers: (name: string, second: string, others: number) => `${name}: ${second}. ${others} more game ${others === 1 ? "session" : "sessions"}. View details`,
  listLabel: "Game sessions",
  taskListLabel: "Download tasks",
  listTitle: (count: number) => `${count} game ${count === 1 ? "session" : "sessions"}`,
  taskListTitle: (count: number) => `${count} download ${count === 1 ? "task" : "tasks"}`,
  rowAction: (action: string, name: string) => `${action}: “${name}”`,
  backToList: "Back to list",
  announce: (name: string, phase: string) => `${name}: ${phase}`,
  detailsLabel: (name: string) => `Game session for “${name}”`,
  progressLabel: "Launch progress",
  stagesLabel: "Launch stages",
  logLabel: "Latest log",
  fullLog: "Full log",
  stageWarnings: (count: number) => `${count} ${count === 1 ? "warning" : "warnings"}`,
  recentTitle: "Just now",
  taskRowLabel: (title: string, status: string) => `${title}: ${status}, view all tasks`,
} satisfies Copy<typeof zh.ISLAND_COPY>;

export const PEEK_COPY = {
  title: PAGE_LABEL.tasks,
  button: (active: number, paused: number, failed: number) =>
    [PAGE_LABEL.tasks, active > 0 ? `${active} in progress` : null, paused > 0 ? `${paused} paused` : null, failed > 0 ? `${failed} failed` : null].filter((part) => part !== null).join(", "),
  activeSummary: (count: number) => `${count} in progress · up to ${MAX_PARALLEL_TASKS} at a time`,
  idle: "Nothing in the queue",
  cancel: "Cancel task",
  pause: "Pause task",
  resume: "Resume task",
  progress: (pct: string, speed: string) => `${pct} · ${speed}`,
  rowProgress: (title: string) => `Progress: ${title}`,
  totalProgress: "Overall download progress",
  failed: (count: number) => `${count} ${count === 1 ? "task" : "tasks"} failed`,
  empty: "Nothing is downloading. When you create an instance, import a modpack, or install a mod, the task is queued here.",
  clearFinished: (count: number) => `Clear finished (${count})`,
  allTasks: "All tasks",
} satisfies Copy<typeof zh.PEEK_COPY>;

export const ACCOUNT_COPY = {
  add: "Add account",
  addLabel: "No accounts yet. Add account",
  current: (name: string, kind: string) => `Current account: ${name}, ${kind}. Switch account`,
  needsRelogin: "Sign-in required",
  menuLabel: "Switch account",
  manage: "Manage accounts",
  manageHint: "Add or delete accounts of any type",
  switchedNextLaunch: (kind: string) => `${kind}. Takes effect at next launch`,
} satisfies Copy<typeof zh.ACCOUNT_COPY>;

export const SIDEBAR_COPY = {
  nav: "Main navigation",
  pins: "Pinned instances",
  create: "New instance",
  createShortcut: "Ctrl+N",
  settingsShortcut: "Ctrl+,",
  pageShortcut: (n: number) => `Ctrl+${n}`,
  settingsWithUpdate: `${PAGE_LABEL.settings}, update available`,
  settingsWithSwitch: (target: UpdateChannel) => `${PAGE_LABEL.settings}, ready to switch to ${updateChannelLabel(target)}`,
  menuLabel: (name: string) => `Actions for “${name}”`,
  installing: "Installing…",
  openDetail: "Open instance details",
  openMods: "Manage mods",
  openSettings: "Instance settings",
  openFolder: "Open instance folder",
  moveUp: "Move up",
  moveDown: "Move down",
  unpin: "Unpin",
} satisfies Copy<typeof zh.SIDEBAR_COPY>;

export const PALETTE_COPY = {
  label: "Command palette",
  inputLabel: "Search",
  placeholder: "Search instances, pages, and actions, or find content in Discover",
  groups: { instance: "Instances", jump: "Go to", action: "Actions", plugin: "Plugins", account: "Accounts", resource: "Content" },
  recentInstances: "Recently played",
  viewAllInstances: (count: number) => `View all ${count} in ${PAGE_LABEL.library}`,
  settingsSection: (section: string) => `${PAGE_LABEL.settings} · ${section}`,
  createInstance: "New instance",
  resourceTabs: { screenshots: "Screenshots", resourcepacks: "Resource packs", shaders: "Shaders" },
  importModpack: "Import a local modpack…",
  pickModpackFailed: "Couldn't open the file picker",
  subscribeModpack: "Subscribe to a modpack via link…",
  changeSkin: "Change skin and cape",
  keywords: {
    screenshots: "screenshots|screen captures",
    resourcepacks: "resourcepacks|resource packs|texture packs",
    shaders: "shaders|shader packs",
    general: "general|after launch|minimize|interface language|game language|accessibility|Microsoft login|client_id",
    download: "download source|proxy|mirror|speed limit|bandwidth|concurrency|CurseForge|BMCLAPI",
    java: "Java|JDK|JRE|runtime|automatic selection|graphics card|dedicated GPU",
    game: "game|memory|RAM|version isolation|defaults|JVM arguments|JVM args|environment variables|launch commands|window resolution|fullscreen|full screen",
    storage: "storage|game directory|game folder|world backups|automatic backups|disk usage|clear cache|dependencies|dependency versions|free disk space",
    appearance: "appearance|theme|light|dark|accent color|UI scale|interface scaling|zoom|animations|reduce motion|petals|background|performance mode",
    plugins: "plugins|extensions|developer mode|plugin index|permissions",
    about: "about|version|diagnostics|diagnostic package|update channel|check for updates|licenses|licences|usage notice|privacy",
    importModpack: "import local modpack|import modpack|mrpack|zip",
    subscribeModpack: "subscribe to modpack|subscription|link",
    changeSkin: "change skin and cape",
  },
  toNight: "Switch to Night",
  toDay: "Switch to Day",
  modeHint: "Theme",
  currentHint: "Current instance",
  viewCrash: "View crash diagnosis",
  openGameDir: "Open game directory",
  switchAccount: (name: string) => `Switch to ${name}`,
  addMicrosoft: "Add Microsoft account",
  addOffline: "Add offline account",
  searchDiscover: (query: string) => `Search Discover for “${query}”`,
  pluginsUnreadable: "Couldn't read plugin commands",
  pluginCrashed: "The plugin ran into an error. Details are in the plugin log",
  footSelect: "Select",
  footRun: "Run",
  footOpen: "Open anytime",
} satisfies Copy<typeof zh.PALETTE_COPY>;

export const TOASTS_COPY = {
  region: "Notifications",
} satisfies Copy<typeof zh.TOASTS_COPY>;

export const DROP_COPY = {
  importHint: "Drop to import",
  authServerHint: "Drop to add the authentication server",
  packLinkHint: "Drop to subscribe to the modpack",
  modsHint: "Drop to add mods",
  notImportable: { title: "Can't import this file", body: "Only .mrpack and .zip files are supported" },
  jarElsewhere: { title: "Drop mods on an instance's Mods tab", body: "Open the instance, switch to the Mods tab, then drop them there" },
  modsLocked: "Can't add mods right now",
  jarsSkipped: (count) => (count === 1 ? "1 .jar file wasn't added" : `${count} .jar files weren't added`),
  jarsSkippedBody: "Drop .jar files separately",
  packsHint: "Drop to add resource or shader packs",
  packsLocked: "Can't add resource or shader packs right now",
  worldLocked: "Can't import worlds right now",
  dataPacksLocked: "Can't add data packs right now",
  installingReason: "An install is writing to this instance's folder. Files can be added when it's done",
  mixedTitle: "Can't import different kinds of files at once",
  mixedBody: (kinds) => `The dropped files include ${kinds.length === 2 ? kinds.join(" and ") : `${kinds.slice(0, -1).join(", ")}, and ${kinds[kinds.length - 1]}`}. Drop each kind separately`,
  groupName: { modpack: "modpacks", world: "worlds", packs: "resource or shader packs", data_packs: "data packs" },
  oneAtATimeTitle: "Some files weren't imported",
  oneAtATimeBody: (name) => `Modpacks and worlds are imported one file at a time. Opened “${name}”`,
  refusedOne: (name) => `Can't import “${name}”`,
  refusedSome: (count) => (count === 1 ? "1 file can't be imported" : `${count} files can't be imported`),
  noInstance: { title: "No instances available", body: "Mods, worlds, resource packs, shader packs, and data packs go into an instance. Create an instance first" },
} satisfies Copy<typeof zh.DROP_COPY>;

export const LOCAL_FILE_COPY = {
  unknown: "This file isn't a modpack, world, resource pack, shader pack, or data pack",
  unreadable: "This file isn't a valid archive, or it's damaged",
  wrappedResourcePack: (folder) => `The resource pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then add that folder on the instance's Resources tab.`,
  wrappedShader: (folder) => `The shader pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then add that folder on the instance's Resources tab.`,
  wrappedDataPack: (folder) => `The data pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then put that folder in the world's datapacks folder.`,
  wrappedResourcePackToast: (folder) => `The resource pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then add that folder on the instance's Resources tab`,
  wrappedShaderToast: (folder) => `The shader pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then add that folder on the instance's Resources tab`,
  wrappedDataPackToast: (folder) => `The data pack is inside the folder “${folder}” in this archive, so the game can't recognize it. Extract the archive, then put that folder in the world's datapacks folder`,
} satisfies Copy<typeof zh.LOCAL_FILE_COPY>;

export const FILE_PICK_COPY = {
  modpack: { title: "Choose a modpack file", filter: "Modpacks" },
  java: { title: "Choose java.exe or javaw.exe", filter: "Java executables" },
  image: { title: "Choose an image", filter: "Images (PNG, JPEG, WebP)" },
  skin: { title: "Choose a skin image", filter: "PNG images" },
  cape: { title: "Choose a cape image", filter: "PNG images" },
  plugin: { title: "Choose a plugin package", filter: `${APP_NAME_EN} plugin packages` },
  world: { title: "Choose a world archive", filter: "World archive (*.zip)" },
  pack: { title: "Choose resource or shader packs", filter: "Resource or shader packs (*.zip)" },
  datapack: { title: "Choose data packs", filter: "Data packs (*.zip)" },
} satisfies Copy<typeof zh.FILE_PICK_COPY>;

export const FOLDER_PICK_COPY = {
  foreignLauncher: { title: "Choose another launcher's folder or an instance folder" },
  world: { title: "Choose a world folder" },
  pack: { title: "Choose a resource or shader pack folder" },
} satisfies Copy<typeof zh.FOLDER_PICK_COPY>;

export const FILE_SAVE_COPY = {
  mrpack: { title: "Export modpack", filter: "Modrinth modpack (*.mrpack)" },
} satisfies Copy<typeof zh.FILE_SAVE_COPY>;

export const PAGE_ERROR_COPY = {
  title: "This page ran into an error",
  body: "The error has been written to the log. If this keeps happening, include the error details when you report the problem.",
  reload: "Reload",
  copy: "Copy error details",
  copied: "Copied",
  detail: "Error details",
} satisfies Copy<typeof zh.PAGE_ERROR_COPY>;

export const SHELL_CRASH_COPY = {
  title: `${APP_NAME_EN} ran into an error`,
  body: "The interface hit an error and can't continue. The error details are below. If this keeps happening, include them when you report the problem.",
} satisfies Copy<typeof zh.SHELL_CRASH_COPY>;

export const SHELL_ACTION_ERROR = {
  minimize: "Couldn't minimize the window",
  maximize: "Couldn't maximize or restore the window",
  close: "Couldn't close the window",
  restore: "Couldn't restore the window",
  attention: "Couldn't flash the taskbar button",
  windowState: "Couldn't read the window state",
  afterLaunch: "Couldn't apply the “After the game starts” setting",
  petalsLog: "Couldn't write the petal downgrade to the diagnostic log",
  pageLog: "Couldn't write the page error to the diagnostic log",
  copy: "Couldn't copy",
  appearance: "Couldn't switch the theme",
  skin: "Couldn't read the account's skin",
  updater: "Couldn't read the update status",
  pagePreload: "Couldn't preload the pages",
  fileDrop: "Couldn't turn on drag and drop",
  readDropped: "Couldn't read the dropped files",
  startupNotices: "Couldn't read the startup notices",
  openDataDir: "Couldn't open the data folder",
  openLink: "Couldn't open the link",
} satisfies Copy<typeof zh.SHELL_ACTION_ERROR>;

export const STARTUP_NOTICE_COPY = {
  dataDirUnwritable: {
    title: "Your data is intact but read-only this session",
    body: (reason: string) => `No accounts or instances were lost. Reason: ${reason}`,
    action: "Open folder",
  },
  configReset: {
    title: "Settings file was damaged, so defaults are in use",
    body: "The original file was renamed and kept in the data folder",
    action: "Open folder",
  },
  configFieldsReset: {
    title: (count: number) => (count === 1 ? "1 setting is using its default for now" : `${count} settings are using their defaults for now`),
    body: (items: readonly string[]) => `This version doesn't recognize the saved ${items.length === 1 ? "value" : "values"}: ${items.join(", ")}`,
    item: (label: string, value: string) => (value === "" ? `${label} (empty)` : `${label} “${value}”`),
    fields: {
      download_source: "File download source",
      version_list_source: "Version list source",
      isolation_policy: "Version isolation",
      "appearance.mode": "Theme",
      "appearance.accent": "Accent color",
      "appearance.cover_background": "Default card background",
      "appearance.ui_scale": "Interface scale",
      after_launch: "After the game starts",
      language: "Language",
      proxy_mode: "Proxy mode",
    },
  },
  credentialsReset: {
    title: "Couldn't read account sign-in info",
    body: "The original file was renamed and kept in the data folder. Sign in to your Microsoft and authlib-injector accounts again",
    action: "Open folder",
  },
} satisfies Copy<typeof zh.STARTUP_NOTICE_COPY>;

export const USAGE_NOTICE_COPY = {
  title: "Usage Notice",
  version: (version: number) => `Version ${version}`,
  lead: `Read this notice in full before you start using ${APP_NAME_EN}.`,
  leadUpdated: "The Usage Notice has been updated. Read it in full and confirm again.",
  languageNote: "This notice is available in Simplified Chinese only.",
  agree: "I have read and agree",
  refuse: "Decline and exit",
  agreeFailed: "Couldn't record your agreement",
  privacy: "View Privacy Notice",
} satisfies Copy<typeof zh.USAGE_NOTICE_COPY>;

/** 正文只有简体中文，这一点跟在副标题的版本号后面。 */
const noticeVersion = (version: number) => `Version ${version} · Available in Simplified Chinese only`;

export const NOTICE_DIALOG_COPY = {
  usage: { title: "Usage Notice", loading: "Reading the Usage Notice…", failed: "Couldn't read the Usage Notice", retry: "Retry", version: noticeVersion },
  privacy: { title: "Privacy Notice", loading: "Reading the Privacy Notice…", failed: "Couldn't read the Privacy Notice", retry: "Retry", version: noticeVersion },
} satisfies Copy<typeof zh.NOTICE_DIALOG_COPY>;

export const SHELL_DEFECT_COPY = {
  missingOnboarding: "The setup wizard module is missing. This build is incomplete and can't finish the first-time setup",
} satisfies Copy<typeof zh.SHELL_DEFECT_COPY>;
