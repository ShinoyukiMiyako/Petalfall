// 设置页文案的英文译表：分区导航、读取、常规、下载、外观与关于。

import { updateChannelLabel } from "../../copy/common";
import { APP_LICENSE, APP_NAME_EN, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type { UpdateInfo } from "../../state/updater/machine";
import type * as zh from "./general-copy.zh-CN";

export const SETTINGS_TITLE = "Settings";
export const SETTINGS_NAV_LABEL = "Settings sections";
export const settingsSubtitle = (section: string) => `${section} · Changes apply immediately`;
export const UNSAVED_LABEL = "Unsaved";
export const gameSettingsSubtitle = (section: string) => `${section} · Most changes apply immediately; items marked “${UNSAVED_LABEL}” apply once saved`;

export const saveFailed = (name: string) => `Couldn't save “${name}”`;

// 导航里这一行默认窗口下只有 122 像素宽，亮着提示点时 104 像素，放不下就截断：写短
export const SECTION_HINT = {
  general: "Launch and language",
  download: "Sources, speed, proxy",
  java: "Runtimes and graphics",
  game: "Memory and launch",
  storage: "Folders, backups, and disk",
  appearance: "Theme, color, motion",
  plugins: "Third-party plugins",
} satisfies Copy<typeof zh.SECTION_HINT>;

export const aboutHint = (version: string) => `Version ${version}`;
export const aboutUpdateHint = (version: string) => `New ${version}`;
export const aboutSwitchHint = (target: UpdateInfo["channel"]) => `${updateChannelLabel(target)} is ready`;
export const UPDATE_DOT_LABEL = "Update available";
export const aboutNavLabel = (section: string, dot: string) => `${section}, ${dot}`;

export const LOAD_COPY = {
  failedTitle: "Couldn't load settings",
  retry: "Retry",
  offlineReason: "Requires an internet connection",
} satisfies Copy<typeof zh.LOAD_COPY>;

// ---------------------------------------------------------------- 常规

export const GENERAL_COPY = {
  launchTitle: "Launch",
  launchSubtitle: `What ${APP_NAME_EN} does after you press “Play”`,
  afterLaunch: "After the game starts",
  followSystemGameLanguage: "Use the system language in games",
  followSystemGameLanguageDesc:
    "Before launch, instances with no language set get the Windows display language. This also replaces the default English that comes with imported modpacks. A language already chosen in the game isn't changed",
  skipAccessibilityOnboarding: "Skip the first-run accessibility screen",
  skipAccessibilityOnboardingDesc:
    "Minecraft's narrator and accessibility prompt isn't shown the first time an instance is launched. This only affects directories where the game has never been launched. Instances that aren't isolated share one directory. Turn this off if you need the narrator",
  advancedTitle: "Advanced",
  clientId: "Microsoft sign-in client_id",
  clientIdDesc: "The client_id of a custom Azure app, used for signing in with Microsoft. For security, the saved value isn't shown",
  clientIdSet: "Set",
  clientIdUnset: "Not set",
  clientIdEdit: "Change",
  clientIdPlaceholderSet: "Enter a client_id to replace the current one",
  clientIdPlaceholderUnset: "Enter a client_id",
  cancel: "Cancel",
  save: "Save",
  clientIdSaved: "client_id saved",
  clientIdClear: "Clear",
  clientIdCleared: "Custom client_id cleared",
  clientIdClearFailed: "Couldn't clear the custom client_id",
  clientIdClearConfirm: {
    title: "Clear the custom client_id?",
    body: "The client_id built into this version will be used instead. If this version doesn't have one, Microsoft sign-in won't be available. Microsoft accounts that signed in with the custom client_id can no longer be renewed, so you'll need to sign in to them again.",
    confirm: "Clear",
    cancel: "Cancel",
  },
} satisfies Copy<typeof zh.GENERAL_COPY>;

export const AFTER_LAUNCH = {
  keep: { label: "Keep open", desc: `The ${APP_NAME_EN} window stays as it is while the game runs, so logs are easy to check` },
  minimize: { label: "Minimize", desc: "Minimizes to the taskbar once the game process starts, and restores the window after the game exits" },
  close: {
    label: `Close ${APP_NAME_EN}`,
    desc: `${APP_NAME_EN} exits after the game starts. Reopen it before the game ends to reconnect. Otherwise, no playtime or crash diagnosis is recorded`,
  },
} satisfies Copy<typeof zh.AFTER_LAUNCH>;

export const AUTO_BACKUP_SKIPPED_NOTE = `“${GENERAL_COPY.afterLaunch}” is set to “${AFTER_LAUNCH.close.label}”, so worlds aren't backed up automatically when the game exits`;

// ---------------------------------------------------------------- 下载

export const DOWNLOAD_COPY = {
  sourceTitle: "Download source",
  sourceSubtitle: "Where game files, loaders, and assets are downloaded from",
  fileSource: "File download source",
  versionListSource: "Version list source",
  versionListDesc: "Where the list of game versions is fetched from",
  recommended: "Recommended",
  speedTitle: "Speed",
  concurrency: "Files downloaded at once",
  concurrencyDesc: "How many files a single task downloads at the same time. The queue itself runs up to 3 tasks in parallel, so this setting adjusts the speed of each task. When “Limit download speed” is on with a low maximum speed, fewer files are downloaded at once automatically.",
  concurrencyValue: (n: number) => (n === 1 ? "1 file" : `${n} files`),
  speedLimit: "Limit download speed",
  speedLimitDesc: `When this is on, downloads of game files, mods, modpacks, Java, and ${APP_NAME_EN} updates share this speed cap. Changes apply to downloads in progress right away.`,
  speedLimitValue: "Maximum speed",
  speedLimitHint: "From 0.1 to 1000 MB/s",
  speedLimitInvalid: "The maximum speed must be a number from 0.1 to 1000",
  speedLimitUnit: "MB/s",
  tasks: "Downloads",
  tasksBusy: (n: number) => (n === 1 ? "1 task in the queue" : `${n} tasks in the queue`),
  tasksIdle: "Nothing in the queue",
  viewTasks: "View tasks",
  curseforgeTitle: "CurseForge",
  restricted: "Download restricted CurseForge files automatically",
  restrictedDesc: `Some authors don't allow launchers to download their files. When this is on, ${APP_NAME_EN} downloads these files directly, using URLs built from their file IDs. If a file still can't be downloaded, please download it manually from the CurseForge website.`,
  watchDownloads: "Detect CurseForge files in the Downloads folder",
  watchDownloadsDesc: `When this is on, ${APP_NAME_EN} checks the system's Downloads folder regularly while the “Files to download manually” list is open. Only files whose names are on the list and whose hashes match are detected, and the original files aren't changed.`,
} satisfies Copy<typeof zh.DOWNLOAD_COPY>;

export const SOURCE_TEXT = {
  auto: { label: "Automatic", desc: "Picks the faster of the official sources and the mirror by speed test. Tries the mirror first if the test can't run" },
  official_first: { label: "Official first", desc: "Connects directly to Mojang and platform CDNs, with the mirror as a fallback. More stable outside mainland China" },
  mirror_first: { label: "Mirror first", desc: "Uses the BMCLAPI mirror, with the official sources as a fallback. Run by bangbang93 and faster in mainland China" },
} satisfies Copy<typeof zh.SOURCE_TEXT>;

export const PROXY_COPY = {
  title: "Proxy",
  subtitle: `Used for downloads, sign-in, content search, and updates. The game's own connections aren't affected`,
  mode: "Proxy mode",
  server: "Proxy server",
  host: "Proxy host",
  port: "Proxy port",
  hostPlaceholder: "Host, e.g. 127.0.0.1",
  portPlaceholder: "Port",
  apply: "Apply",
  serverHint: "Enter the host and port, then press “Apply”",
} satisfies Copy<typeof zh.PROXY_COPY>;

export const PROXY_MODE = {
  system: {
    label: "System proxy",
    desc: "Uses the Windows proxy settings, including what tools such as Clash set when their “System proxy” option is on. Environment variables such as HTTPS_PROXY take priority if they're set",
  },
  none: { label: "No proxy", desc: "Always connects directly, ignoring system settings and environment variables" },
  http: { label: "HTTP proxy", desc: "Connects through the HTTP proxy entered below. Local addresses (localhost, 127.0.0.1) are still reached directly" },
  socks5: { label: "SOCKS5 proxy", desc: "Connects through the SOCKS5 proxy entered below, which also resolves domain names. Local addresses are still reached directly" },
} satisfies Copy<typeof zh.PROXY_MODE>;

export const PROXY_HOST_ERROR = {
  whitespace: "The host can't contain spaces",
  scheme: "Enter only the host, without a prefix such as http://",
  path: "Enter only the host, without /, ?, #, or anything after them",
  credentials: "Proxies that need a username and password aren't supported",
  with_port: "Enter the port in the box on the right",
  malformed: "Invalid host. IPv6 addresses can be enclosed in square brackets",
  too_long: "The host name is too long",
} satisfies Copy<typeof zh.PROXY_HOST_ERROR>;

export const PROXY_PORT_ERROR = {
  not_number: "The port can only contain digits",
  out_of_range: "The port must be between 1 and 65535",
} satisfies Copy<typeof zh.PROXY_PORT_ERROR>;

// ---------------------------------------------------------------- 外观

export const APPEARANCE_COPY = {
  modeTitle: "Theme",
  modeSubtitle: "Applies immediately and is saved on this computer",
  accentTitle: "Accent color",
  accentSubtitle: "Colors buttons, selected items, progress bars, and petals",
  motionTitle: "Background and motion",
  petals: "Falling petals",
  petalsDesc: "A few pixel petals drift slowly down the Home background and make way for the pointer",
  petalsReduced: "“Reduce motion” is on, so the petals are scattered in place and don't move",
  panorama: "Cherry grove panorama",
  panoramaDesc: "Replaces the Home background with the vanilla cherry grove panorama. Petals still fall in front of it. The panorama is read from the game files on this computer.",
  panoramaMissing: "No game version on this computer has the cherry grove panorama. Install any 1.20.x version to turn this on",
  reduceMotion: "Reduce motion",
  reduceMotionDesc:
    "Petals stop falling, and all movement and scaling stops, such as card parallax and buttons shrinking when pressed. Page changes only fade in. If Windows is set to reduce motion, this applies whatever you choose here.",
  systemReduced: "On in Windows",
  performanceMode: "Performance mode",
  performanceModeDesc: "Reduces motion and turns off shadows and transparency on cards and popups",
  performanceModeOn: "Performance mode is on",
  petalsPerformance: "“Performance mode” is on, so the petals are scattered in place and don't move",
  scaleTitle: "Interface scale",
  scaleSubtitle: "Changes the size of text and controls. The minimum window size changes with it",
  coverBackground: "Default card background",
  coverBackgroundDesc:
    "Used by instances whose card background is set to “Default”. “Block tiles” uses the texture of the cover block, read from the game files on this computer.",
  coverBackgroundNoArt:
    "Used by instances whose card background is set to “Default”. There are no vanilla textures on this computer yet, so “Block tiles” shows gradient petals for now.",
} satisfies Copy<typeof zh.APPEARANCE_COPY>;

export const COVER_STYLE_LABEL = {
  art: "Gradient petals",
  texture: "Block tiles",
} satisfies Copy<typeof zh.COVER_STYLE_LABEL>;

// ---------------------------------------------------------------- 关于

export const ABOUT_COPY = {
  versionLine: (v: string) => `Version ${v}`,
  infoTitle: "Version information",
  copy: "Copy",
  copied: "Copied",
  versionRow: "Version",
  channelRow: "Release channel",
  localBuild: "Local build",
  builtRow: "Build date",
  licenseRow: "License",
  assetLicenseRow: "Asset license",
  sourceRow: "Source code",
  infoText: (rows) =>
    [
      `${rows.name} ${rows.version}`,
      `Release channel: ${rows.channel}`,
      `Build date: ${rows.built}`,
      `License: ${rows.license}`,
      `Asset license: ${rows.assetLicense}`,
      `Source code: ${rows.source}`,
    ].join("\n"),
  supportTitle: "Support",
  docs: "Documentation",
  docsDesc: `User guides on the ${APP_NAME_EN} website, opened in the system browser. Available in Simplified Chinese only`,
  docsFailed: "Couldn't open the documentation",
  diagnosticsHint: "When reporting a game issue, select the affected instance to include its game logs, crash reports, and mod list. Check the contents before sharing",
  diagnosticsScope: "Diagnostic bundle contents",
  launcherOnly: `${APP_NAME_EN} logs only`,
  includeInstance: (name: string) => `Include instance “${name}”`,
  exportDiagnostics: "Export",
  openLogs: "Open log folder",
  openLogsDesc: "Raw log files, which contain player names and paths on this computer. Attach a diagnostic bundle when you report a problem",
  open: "Open",
  openLogsFailed: "Couldn't open the log folder",
  legalTitle: "Notices and licenses",
  licenses: "Third-party licenses",
  licensesDesc: "The fonts and dependencies distributed with the app, with their versions and licenses",
  view: "View",
  licensesSubtitle: (n: number) => `${n === 1 ? "1 package" : `${n} packages`}, generated from the dependency tree at build time`,
  licensesNpm: "Frontend dependencies and fonts",
  licensesCargo: "Rust dependencies",
  licensesRuntime: "Plugin runtime",
  licensesLoading: "Reading the license list…",
  licensesFailed: "Couldn't read the third-party license list",
  licensesHeadName: "Name",
  licensesHeadVersion: "Version",
  licensesHeadLicense: "License",
  // 须知与隐私说明的正文只有简体中文，打开之前就写明
  usageNotice: "Usage Notice",
  usageNoticeDesc: `What ${APP_NAME_EN} does and doesn't do, with notes on download sources, accounts, and liability. Available in Simplified Chinese only`,
  privacyNotice: "Privacy Notice",
  privacyNoticeDesc: `The addresses ${APP_NAME_EN} connects to and the data it keeps on this computer. Available in Simplified Chinese only`,
  licenseText: "Full license",
  licenseTextDesc: `The original English text of ${APP_LICENSE}, distributed with the app`,
  licenseTextSubtitle: `${APP_LICENSE}. The full license is available in English only`,
  licenseTextLoading: "Reading the full license…",
  licenseTextFailed: "Couldn't read the full license",
  additionalTerms: "Additional terms",
  additionalTermsDesc: "Additional terms under section 7 of the AGPL: attribution must be kept, modified versions must use a different name and icon, and no trademark rights are granted",
  additionalTermsSubtitle: "The Chinese text prevails; an English version is included",
  additionalTermsLoading: "Reading the additional terms…",
  additionalTermsFailed: "Couldn't read the additional terms",
  assetLicense: "Asset license",
  assetLicenseDesc: `Which art and brand assets are licensed under ${ASSET_LICENSE}, and how to credit them`,
  assetLicenseSubtitle: "The Chinese text prevails; an English version is included",
  assetLicenseLoading: "Reading the asset license…",
  assetLicenseFailed: "Couldn't read the asset license",
  feedback: "Report a problem",
  feedbackDesc: "Report problems or make suggestions on the repository's Issues page. Opens in the system browser",
  feedbackFailed: "Couldn't open the Issues page",
  // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
  copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
  freeSoftware: `${APP_NAME_EN}'s program code is free software. You may redistribute and modify it under ${APP_LICENSE} and its additional terms. The program code is provided as is, with no warranty.`,
  assetsNotice: `The app icon, the pixel petal mark, and the other art assets listed in the asset license are licensed separately under ${ASSET_LICENSE}: you may share them unmodified for non-commercial purposes with attribution, but may not use them commercially or share modified versions.`,
  // 受保护的名称有中英两个；中文名不写进英文界面，只点到有它
  brandNotice: `No trademark rights are granted in the “${APP_NAME_EN}” name, its Chinese name, or the logo. If you give others a build of a modified version, use a name and icon that can't be confused with them, and state that the version doesn't come from the original author.`,
  disclaimer: `Minecraft is a trademark of Mojang Studios. Vanilla artwork such as instance icons, skins, and the panorama is read from the game files on this computer and isn't distributed with ${APP_NAME_EN}. Information and files for mods and modpacks come from Modrinth and CurseForge. Chinese mod names are compiled from MCMod (mcmod.cn, CC BY-NC-SA 3.0 CN). ${APP_NAME_EN} is a community open-source project, not affiliated with Mojang Studios or Microsoft.`,
  infoFailed: "Couldn't read the version information",
} satisfies Copy<typeof zh.ABOUT_COPY>;
