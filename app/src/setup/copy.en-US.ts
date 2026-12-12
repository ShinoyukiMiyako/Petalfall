// 引导程序界面文案的英文译表，与 copy.zh-CN.ts 同形。

import { APP_LICENSE, APP_NAME_EN, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../lib/app-info";
import type { SetupCopy } from "./copy";

// 只说代码按 AGPL 开源：美术素材另按素材许可授权，说成整个程序都按 AGPL 就成了对素材的默示许可
const LEGAL_NOTE = `${APP_NAME_EN}'s code is open source under ${APP_LICENSE} with additional terms, and its art assets are licensed under ${ASSET_LICENSE}. It comes with no warranty. You may redistribute it under those licenses.`;
const DATA_UNTOUCHED = "Your settings, accounts, and game files stay as they are.";
/** 换到更慢通道装上的是更早的版本：「换到」页确认之前与完成页说同一句。 */
const SWITCH_KEPT = (ci: string, cp: string) => `Your accounts and game files are kept. Settings added in ${ci} may return to their defaults once you change settings in ${cp}.`;
/** 覆盖安装换位置等于搬数据目录，这时不能叫人换文件夹。 */
const LOCKED_LOCATION = "The existing install can't move.";

export const SETUP_COPY: SetupCopy = {
  channel: { dev: "Preview", beta: "Beta", stable: "Stable" },
  frame: {
    minimize: "Minimize",
    close: "Close",
    closeBlocked: "Can't close while installing",
    versionLine: (version) => `Version ${version}`,
    legalLink: "License and source",
  },
  welcome: {
    title: `Install ${APP_NAME_EN}`,
    lead: "Download, manage, and launch Minecraft: Java Edition. Mods, worlds, and accounts all in one place.",
    interrupted: "The last install didn't finish.",
    locationLabel: "Location",
    change: "Change",
    legalNote: LEGAL_NOTE,
    install: "Install",
  },
  location: {
    title: "Choose a location",
    lead: "The app, settings, accounts, and the default game directory are all stored here.",
    inputLabel: "Location",
    browse: "Browse",
    shortcut: "Add a desktop shortcut",
    useDefault: "Use default",
    back: "Back",
    installHere: "Install here",
    issue: {
      empty: "Enter a location",
      relative: "Use a full path, starting with the drive letter",
      bang: "The path can't contain “!”, or Java won't be able to read the game files there",
      forbidden: "This location isn't suitable for the app and game files. Choose another folder",
      minecraft: `This is a game folder, so it can't be the install location. After installing, add it as a game directory in ${APP_NAME_EN}`,
      network: "Network locations aren't supported. Choose a local drive",
      unwritable: "Can't write here. Choose a folder you can write to",
      no_space: "Not enough space on this drive",
    },
    dataIncompatible: {
      named: (channel, writtenBy) => `The data here has been used by a newer version of ${APP_NAME_EN}, and this installer can't read it. Choose another location, or install ${channel} ${writtenBy} or later`,
      unnamed: `The data here has been used by a newer version of ${APP_NAME_EN}, and this installer can't read it. Choose another location, or install a newer version`,
      unreadable: "The data format record here can't be read. Choose another location",
    },
    resume: "This folder has settings and game files from before. They'll carry over.",
    nested: `This folder already has other files, so setup will make a ${APP_NAME_EN} folder inside it`,
    notEmpty: "This folder already has other files. An empty folder is a better choice",
    finalPath: (path) => `Will install to ${path}`,
    space: (needed, free) => `Needs about ${needed}, ${free} free on this drive`,
  },
  blocked: {
    title: `${APP_NAME_EN} is running`,
    lead: `Installing would force it to quit, and downloads in progress and unsaved changes would be lost. Close ${APP_NAME_EN} and setup will continue on its own.`,
    checkAgain: "Check again",
    back: "Back",
  },
  installing: {
    title: {
      fresh: () => `Installing ${APP_NAME_EN}`,
      upgrade: (version) => `Updating to ${version}`,
      repair: () => `Reinstalling ${APP_NAME_EN}`,
      switch: (channel, version) => `Switching to ${channel} ${version}`,
    },
    phase: {
      unpack: "Unpacking",
      write: "Writing files",
      verify: "Checking result",
    },
    slow: "Taking longer than usual. Antivirus scans can slow this down",
    progressLabel: "Install progress",
  },
  done: {
    title: {
      fresh: () => "All set",
      upgrade: (version) => `Updated to ${version}`,
      repair: () => "Reinstalled",
      switch: (channel, version) => `Switched to ${channel} ${version}`,
    },
    firstRun: `${APP_NAME_EN} will walk you through the game directory, Java, and accounts on first launch.`,
    kept: "Your settings, accounts, and game files are untouched.",
    switchKept: SWITCH_KEPT,
    elevated: `Setup is running as administrator, so it won't open ${APP_NAME_EN} for you. Open it from the Start menu.`,
    open: `Open ${APP_NAME_EN}`,
    close: "Close",
  },
  failed: {
    reason: {
      dir_unwritable: { title: "Can't write to this location", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION} Make sure you can write to this folder, then try again.` : "Choose a folder you can write to, then try again.") },
      disk_full: { title: "Not enough disk space", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION} Free up some space, then try again.` : "Free up some space or choose another drive, then try again.") },
      exe_in_use: { title: "A program file is in use", body: () => `Another program is using ${APP_NAME_EN}'s program file, so setup can't replace it. Close that program and try again. Details are below.` },
      extract_failed: { title: "Couldn't unpack the installer", body: () => "Antivirus software may have blocked it. Allow it and try again, or download a fresh copy." },
      payload_exit: { title: "The install didn't finish", body: (detail) => `The installer quit early with code ${detail}.` },
      verify_failed: { title: "The install didn't finish", body: () => "The installer reported success, but the check afterwards failed. The failed items are below." },
    },
    channelRevert: (body) => `${body} To stay on your previous channel, change the update channel back in ${APP_NAME_EN} under Settings > About.`,
    retry: "Retry",
    changeLocation: "Choose another location",
    openLog: "Open log",
    report: "Report a problem",
    standardInstaller: "Use the standard installer",
    back: "Back",
  },
  installed: {
    kind: {
      upgrade: {
        title: (installed) => `${APP_NAME_EN} ${installed} found`,
        lead: (_, payload) => `You can update to ${payload}. ${DATA_UNTOUCHED}`,
        cross: (cp, payload) =>
          `You can update to ${cp} ${payload}. ${DATA_UNTOUCHED} Afterwards ${APP_NAME_EN} checks for updates on the update channel chosen in its settings, or on ${cp} if none was chosen.`,
        switching: (ci, installed, cp, payload) => `${ci} ${installed} is installed. You can switch to ${cp} ${payload}, and ${APP_NAME_EN} will then check for ${cp} updates. ${DATA_UNTOUCHED}`,
      },
      same: {
        title: (installed) => `${APP_NAME_EN} ${installed} is already installed`,
        lead: () => `Reinstalling repairs damaged files. ${DATA_UNTOUCHED}`,
      },
      newer: {
        title: () => `A newer version of ${APP_NAME_EN} is installed`,
        lead: {
          same_channel: (installed, payload) => `${installed} is installed. This installer is for the earlier ${payload}, which can't be installed over it.`,
          slower_channel: (ci, installed, cp, payload) =>
            `${ci} ${installed} is installed, and this installer is for the earlier ${cp} ${payload}. Automatic updates don't switch channels this way, so nothing was installed. To move to ${cp}, run a ${cp} installer directly.`,
          faster_channel: (ci, installed, cp, payload) =>
            `${ci} ${installed} is installed, and this installer is for the earlier ${cp} ${payload}. You can't switch this way. To move to ${cp}, choose ${cp} as the update channel in ${APP_NAME_EN} under Settings > About. The update will be installed automatically once ${cp} has a version newer than ${installed}.`,
          unknown_channel: (installed, payload) => `${installed} is installed. This installer is for ${payload}, and an earlier version can't be installed over it.`,
        },
      },
      broken: {
        title: () => "The last install is incomplete",
        lead: () => `Reinstalling restores the missing files. ${DATA_UNTOUCHED}`,
      },
      switch: {
        title: (cp) => `Switch to ${cp}`,
        lead: (ci, installed, cp, payload) =>
          `${ci} ${installed} is installed, and this installer is for the earlier ${cp} ${payload}. After switching, ${APP_NAME_EN} checks for ${cp} updates. ${SWITCH_KEPT(ci, cp)}`,
      },
    },
    dataTooNew: {
      title: "This installer can't read your current data",
      named: (channel, writtenBy, payload) =>
        `The data on this computer has been used by ${channel} ${writtenBy}, and this installer (${payload}) can't read it. Nothing was installed, and ${APP_NAME_EN}'s program files and data were left unchanged. To keep using this data, install ${channel} ${writtenBy} or later.`,
      unnamed: (payload) =>
        `The data on this computer has been used by a newer version of ${APP_NAME_EN}, and this installer (${payload}) can't read it. Nothing was installed, and ${APP_NAME_EN}'s program files and data were left unchanged. To keep using this data, install a newer version.`,
    },
    dataUnreadable: {
      title: "Can't read the data format record on this computer",
      lead: (path, reason) =>
        `${path}: ${reason}. It's unclear whether this installer can use the data here, so nothing was installed and ${APP_NAME_EN}'s program files and data were left unchanged. Include this path and reason if you report the problem.`,
      reason: {
        read_failed: (error) => `the file couldn't be read: ${error}`,
        not_json: (error) => `not valid JSON: ${error}`,
        not_object: (found) => `found ${found} instead of a JSON object`,
        no_number: "data_format is missing",
        not_integer: (found) => `data_format is ${found}, not an integer`,
        out_of_range: (found) => `data_format isn't an integer from 1 to 4294967295: ${found}`,
      },
      jsonKind: { null: "null", bool: "a Boolean value", number: "a number", string: "a string", array: "an array", object: "an object" },
    },
    closedForUpdate: (lead) => `${lead} ${APP_NAME_EN} closed for the update. You can reopen it here.`,
    locationLabel: "Location",
    update: "Update",
    switchTo: (cp) => `Switch to ${cp}`,
    reinstall: "Reinstall",
    open: `Open ${APP_NAME_EN}`,
    legalNote: LEGAL_NOTE,
  },
  legal: {
    title: "License and source",
    freeSoftware: `${APP_NAME_EN}'s program code is free software. You may redistribute and modify it under ${APP_LICENSE} and its additional terms. The program code is provided as is, with no warranty.`,
    documents: "License texts",
    licenseHeading: "Full license",
    englishOnly: "The full license is available in English only",
    licenseFailed: "Couldn't read the full license",
    termsHeading: "Additional terms",
    termsFailed: "Couldn't read the additional terms",
    assetsHeading: "Asset license",
    assetsFailed: "Couldn't read the asset license",
    chinesePrevails: "Chinese text prevails, English included",
    sourceLink: "View source code",
    thirdPartyHeading: "Third-party licenses",
    thirdPartyLoading: "Reading the license list…",
    thirdPartyFailed: "Couldn't read the third-party license list",
    // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
    copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
    assets: `The app icon, the pixel petal mark, and the other art assets listed in the asset license are licensed separately under ${ASSET_LICENSE}: you may share them unmodified for non-commercial purposes with attribution, but may not use them commercially or share modified versions.`,
    trademark: `Minecraft is a trademark of Mojang Studios. ${APP_NAME_EN} is a community open-source project, not affiliated with Mojang Studios or Microsoft.`,
    back: "Back",
  },
  fatal: {
    title: "Setup can't continue",
    lead: "Try opening it again. The original error is below. Include it if you report the problem.",
    close: "Close",
  },
};
