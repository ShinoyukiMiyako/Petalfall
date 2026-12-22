// 首次启动向导文案的英文译表，与 copy.zh-CN.ts 同形。

import { SETTINGS_SECTION_LABEL } from "../../copy/common.en-US";
import { dataWriterName, newerVersionToInstall } from "../../copy/data-format";
import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const WIZARD_LABEL = "First-time setup" satisfies Copy<typeof zh.WIZARD_LABEL>;

export const STEP_COPY = {
  gameDir: {
    name: "Game directory",
    title: "Where to keep game files",
    desc: "Versions, worlds, and mods are all kept in this directory. You can change it or add more folders in Settings at any time.",
  },
  java: {
    name: "Java",
    title: "Java on this computer",
    desc: `Different game versions need different versions of Java. ${APP_NAME_EN} picks the right one for each game version and can download any that are missing.`,
  },
  account: {
    name: "Account",
    title: "Choose an account to play with",
    desc: "If you own Minecraft, use a Microsoft account. If you only play singleplayer or on offline-mode servers, you can start with an offline account.",
  },
  download: {
    name: "Downloads",
    title: "How to handle restricted CurseForge files",
    desc: `Some authors on CurseForge don't allow launchers to download their files. By default, these files are listed when they come up and have to be downloaded manually from the website. ${APP_NAME_EN} can also download them directly. You can change this later in Settings > ${SETTINGS_SECTION_LABEL.download}.`,
  },
  appearance: {
    name: "Appearance",
    title: "Choose an appearance",
    desc: `You can change this at any time in Settings > ${SETTINGS_SECTION_LABEL.appearance}.`,
  },
} satisfies Copy<typeof zh.STEP_COPY>;

export const stepCounter = ((n, total) => `Step ${n} of ${total}`) satisfies Copy<typeof zh.stepCounter>;

export const FOOTER_COPY = {
  back: "Back",
  skip: "Skip",
  next: "Next",
  startNow: "Start now",
  finish: "Get started",
  preparing: "Preparing…",
  skippedTag: "Skipped",
  stepsLabel: "Setup steps",
  finishFailed: "Couldn't save the first-time setup",
} satisfies Copy<typeof zh.FOOTER_COPY>;

export const LANGUAGE_COPY = {
  label: "Language",
  saveFailed: "Couldn't save “Language”",
  pending: "Changes take effect after you reload.",
  reload: "Reload",
  blocked: {
    tasks: "Can't reload while downloads are in progress",
    game: "Can't reload while the game is running",
    update: `Can't reload while ${APP_NAME_EN} is updating`,
  },
} satisfies Copy<typeof zh.LANGUAGE_COPY>;

export const DIR_COPY = {
  field: "Game directory",
  browse: "Browse",
  useDefault: "Use default location",
  autoCreate: "If the directory doesn't exist, it will be created",
  hasFiles: "This directory already has game files, which will be used as they are. Existing worlds and mods won't be changed.",
  othersTitle: "Folders from other launchers",
  othersDesc: "Adding a folder only records it. The current game directory stays the same. To play the instances in these folders, switch to them in the Library. Worlds and mods won't be moved or changed.",
  othersCount: (picked, total) => `${picked}/${total}`,
  none: "No folders from other launchers were found. You can add them later in Settings.",
  empty: "The game directory can't be empty",
  bang: "The path can't contain “!”, or Java won't be able to read the game files there",
  dataTooNew: (writer) =>
    `This folder has been used by ${dataWriterName(writer)}, and this version can't read the instances in it. Choose another folder, or install ${newerVersionToInstall(writer)} and try again.`,
  dataFormatUnreadable: (reason) => `Couldn't read the data format record in this folder (${reason}). Choose another folder.`,
  pickFailed: "Couldn't open the folder picker",
  settingsFailed: "Couldn't load the default game directory",
  discoverFailed: "Couldn't look for folders from other launchers",
  retry: "Retry",
} satisfies Copy<typeof zh.DIR_COPY>;

export const JAVA_STEP_COPY = {
  scanning: "Looking for Java on this computer…",
  runtime: (major) => `Java ${major}`,
  vendor: (vendor, version) => `${vendor} ${version}`,
  bits64: "64-bit",
  bits32: "32-bit",
  incomplete: "Incomplete",
  more: (n) => `${n} more`,
  emptyTitle: "No Java found on this computer",
  emptyBody: "Turn on automatic downloads below, and the matching version will be downloaded the first time you launch the game.",
  autoDownload: "Download Java automatically",
  autoDownloadDesc: "Downloads the right version if no matching runtime is found at launch",
  failed: "Couldn't finish looking for Java",
  retry: "Retry",
  saveFailed: "Couldn't save “Download Java automatically”",
} satisfies Copy<typeof zh.JAVA_STEP_COPY>;

export const ACCOUNT_STEP_COPY = {
  added: "Added",
  addOther: "Add another account",
  offlineReason: "Connect to the internet to sign in",
  loginFailed: "Couldn't open the sign-in dialog",
} satisfies Copy<typeof zh.ACCOUNT_STEP_COPY>;

export const LOGIN_OPTION_COPY = {
  microsoft: { name: "Microsoft account", desc: "Verifies that you own the game, works on every online server" },
  offline: { name: "Offline account", desc: "No internet needed, for singleplayer and offline-mode servers" },
  authlib: { name: "authlib-injector", desc: "LittleSkin and other third-party authentication servers" },
} satisfies Copy<typeof zh.LOGIN_OPTION_COPY>;

export const DOWNLOAD_STEP_COPY = {
  restricted: "Download restricted CurseForge files automatically",
  restrictedDesc: `${APP_NAME_EN} will download these files directly, using URLs built from their file IDs. If a file still can't be downloaded, please download it manually from the CurseForge website.`,
  saveFailed: "Couldn't save “Download restricted CurseForge files automatically”",
} satisfies Copy<typeof zh.DOWNLOAD_STEP_COPY>;

export const APPEARANCE_STEP_COPY = {
  mode: "Theme",
  accent: "Accent color",
  petals: "Falling petals",
  petalsDesc: "A few pixel petals drift slowly down the Home background",
  saveFailed: (name) => `Couldn't save “${name}”`,
} satisfies Copy<typeof zh.APPEARANCE_STEP_COPY>;
