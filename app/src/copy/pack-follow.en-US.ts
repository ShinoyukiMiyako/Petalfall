// 启动前整合包检查、门禁拦截、自动跟随确认、平台链接订阅与安全列表文案的英文译表。
// 自动跟随确认页、链接订阅与启动前确认卡不暗示整合包经过审核：不写 verified、approved、safe 这类说法，核对一律写 check。

import type { Platform } from "../domain/types";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./pack-follow.zh-CN";
import { PLATFORM_NAME } from "./platform-name";

export const PACK_CHECK_COPY = {
  title: "Checking modpack",
  checking: "Checking the modpack…",
  shortStatus: "Pre-launch check",
  skip: "Skip check",
  skipAndLaunch: "Skip check and play",
  skipInstance: (name: string) => `Skip the check and play “${name}”`,
  cancel: "Cancel",
  cancelInstance: (name: string) => `Cancel the pre-launch check for “${name}”`,
  busyReason: "Can't launch while the modpack is being checked",
  hintLabel: "Modpack notice",
} satisfies Copy<typeof zh.PACK_CHECK_COPY>;

export const PACK_GATE_COPY = {
  confirmReason: {
    newDependency: (title: string, createdAt: string | null, downloads: string) =>
      createdAt === null ? `New dependency “${title}” (total downloads: ${downloads})` : `New dependency “${title}” (created ${createdAt}; total downloads: ${downloads})`,
    newUploader: "This version was published by a new uploader",
  },
  confirm: {
    title: "Confirm modpack update",
    subtitle: (version: string) => `New version ${version} needs confirmation before launch`,
    reasonsTitle: "The following needs confirmation",
    summaryTitle: "Summary of changes",
    authoredNote: "Names, version numbers, and file names are provided by the modpack author",
    trustNote: "Files included in the modpack come from its author and can run any program on this computer. Update only if you trust the author.",
    updateAndLaunch: "Update and play",
    launchCurrent: "Play current version",
    cancel: "Cancel",
  },
  notice: {
    unreachableTitle: (platform: Platform) => `Couldn't connect to ${PLATFORM_NAME[platform]}`,
    unreachableBody: {
      key_unusable: (platform: Platform, version: string) =>
        `Couldn't connect to ${PLATFORM_NAME[platform]}. Updating ${APP_NAME_EN} may fix this. Launched with the current version, ${version}`,
      rate_limited: (platform: Platform, version: string) => `Too many requests to ${PLATFORM_NAME[platform]}. Launched with the current version, ${version}`,
      server_error: (platform: Platform, version: string) => `${PLATFORM_NAME[platform]} is temporarily unavailable. Launched with the current version, ${version}`,
      incomplete: (platform: Platform, version: string) =>
        `Couldn't read all the version information from ${PLATFORM_NAME[platform]}. Launched with the current version, ${version}`,
      network: (version: string) => `The connection timed out or was interrupted. Launched with the current version, ${version}`,
    },
    notVerifiedTitle: "Couldn't check the new version's contents",
    notVerifiedBody: (version: string) => `Launched with the current version, ${version}`,
    updatesPausedTitle: "Modpack updates are paused",
    updatesPausedBody: {
      auto: "Automatic updates before launch are paused for now. Launched with the current version",
      apply: "Modpack updates are paused for now. Launched with the current version",
      source: "Modpack updates from this source are paused for now. Launched with the current version",
    },
    deferredTitle: "Automatic modpack update postponed",
    deferredBody: (version: string, applyAfter: string) => `New version ${version} will be applied automatically after ${applyAfter}. This launch uses the current version`,
    contentChangedTitle: "The current version was changed after release",
    contentChangedBody: (version: string) => `${version} on the platform doesn't match what was imported. This launch uses the current version`,
    ownershipChangedTitle: "The modpack's ownership has changed",
    ownershipChangedBody: "Updates are now set to “Notify”, and this launch uses the current version. To keep updating automatically, confirm again on the instance page",
    takedownAcknowledgedHint: (untilDate: string) => `The current version was withdrawn from the platform. No more reminders until ${untilDate}`,
  },
  updateFailed: {
    title: (name: string) => `Couldn't update the modpack for “${name}”`,
    retry: "Retry",
    launchCurrent: "Play current version",
    viewDetail: "View details",
  },
  rollbackFailed: {
    title: (name: string) => `Couldn't roll back the modpack for “${name}”`,
    viewDetail: "View details",
  },
  takedown: {
    title: "The current version was withdrawn from the platform",
    bodyUnused: (version: string) =>
      `Version ${version} was withdrawn from the platform. The author may have deleted it, or it may contain malicious code. This version hasn't been launched yet.`,
    bodyLaunched: (version: string) =>
      `Version ${version}, which has already been launched, was withdrawn from the platform. The author may have deleted it, or it may contain malicious code. To be safe, please change your Microsoft account password and sign out on all devices, check the other accounts you use, and run a full antivirus scan of this computer.`,
    openAccountSecurity: "Open Microsoft account security",
    rollBack: "Go back to the previous version",
    useLatest: (version: string) => `Use ${version} instead`,
    useOlder: (version: string) => `Use earlier version ${version} instead`,
    launchAnyway: "Play anyway",
    launchAnywayNote: "“Play anyway” uses the existing files and turns off this reminder for 7 days",
    cancel: "Cancel",
  },
  blocked: {
    title: "This instance was blocked from launching",
    cause: {
      revoked_project: "This modpack is marked as revoked on the security list, so it can't be launched.",
      revoked_version: "The current version of this modpack is marked as revoked on the security list, so it can't be launched.",
      revoked_file: (path: string) => `The file ${path} in this modpack is marked as revoked on the security list, so the modpack can't be launched.`,
      platform_malware: "The platform has flagged the current version of this modpack as malicious, so it can't be launched.",
    },
    safetyAdvice:
      "If the game has been launched with this version, please change your Microsoft account password and sign out on all devices, check the other accounts you use, and run a full antivirus scan of this computer.",
    openAccountSecurity: "Open Microsoft account security",
    rollBack: "Go back to the previous version",
    detach: "Disable modpack mods and convert to a regular instance",
    cancel: "Cancel",
  },
  detached: {
    title: "Converted to a regular instance",
    body: (disabled: number) =>
      disabled > 0
        ? `Disabled ${disabled === 1 ? "1 managed mod" : `${disabled} managed mods`}. The modpack record was moved to the backup location`
        : "The instance no longer follows the modpack. The modpack record was moved to the backup location",
  },
  actionError: {
    acknowledgeTakedown: "Couldn't save the choice about the withdrawn version",
    detach: "Couldn't convert to a regular instance",
    openAccountSecurity: "Couldn't open Microsoft account security",
  },
} satisfies Copy<typeof zh.PACK_GATE_COPY>;

export const AUTO_FOLLOW_COPY = {
  dialogTitle: "Update automatically before each launch?",
  authoredNote: "The name, author, and version numbers below come from the platform's project page",
  loading: "Reading modpack information…",
  loadFailed: "Couldn't load the automatic update preview",
  retry: "Retry",
  staleNotice: "This modpack's information has changed and was reloaded. Review it again before confirming.",
  kvPlatform: "Platform",
  kvProjectId: "Project ID",
  kvAuthor: "Author",
  kvMembers: "Team members",
  kvOrganization: "Organization",
  kvCreatedAt: "Created",
  kvDownloads: "Downloads",
  kvPageUrl: "Full URL",
  kvLine: "Version line",
  kvCurrentVersion: "Current version",
  kvTargetVersion: "Target version",
  kvFiles: "Files",
  filesSummary: (platformFiles: number, bundledFiles: number) => `${platformFiles} from the platform · ${bundledFiles} included in the modpack`,
  unlistedNote: "This project is currently unlisted on the platform",
  askFirstTitle: "Automatic updates will still ask first about the following",
  riskExecution:
    "Once this is on, every new version that this modpack's publisher releases on the platform will be installed automatically before the game launches. This is the same as letting the publisher run any program on this computer. If the publisher's platform account is stolen, whoever stole it can do the same. Turn this on only for modpacks you trust.",
  riskServer:
    "If the server you play on isn't run by this modpack's author, it may not be upgraded at the same time, and you may not be able to join it after an automatic update. In that case, keep updates set to “Notify”.",
  delay24hLabel: "Wait 24 hours after release before applying new versions automatically",
  delay24hHint: "When on, a new version is applied before launch only once it has been out for 24 hours",
  confirm: "Turn on automatic updates",
  cancel: "Cancel",
  enabledToast: "Automatic updates before launch are on",
  enableFailed: "Couldn't turn on automatic updates",
  suspendedError: "Automatic updates are paused for now and can't be turned on",

  followAutoHint: "Checks for and applies new versions on the same version line before launch",
  delay24hToggle: "Wait 24 hours after release before applying new versions automatically",
  delaySaveFailed: "Couldn't save the update delay setting",
  resumeAuto: "Resume automatic updates",

  copyVersionLink: "Copy link to this version",
  copiedLink: "Copied the link to this version",
  copiedLinkNoHash: "Link copied. This version has no recorded modpack hash, so the link doesn't include one to check against",
  copyLinkFailed: "Couldn't create the version link",

  followAfterTitle: (name: string) => `“${name}” is installed`,
  followAfterBody: "Choose whether to turn on automatic updates before launch for this instance",
  followAfterAction: "Review",
} satisfies Copy<typeof zh.AUTO_FOLLOW_COPY>;

export const PACK_LINK_COPY = {
  entryButton: "Subscribe to modpack",
  dialogTitle: "Subscribe to modpack",
  dialogDesc:
    "Paste a link to a modpack's project page or version page on Modrinth or CurseForge, or a server modpack subscription link from the server owner (ending in #petalfall-key=…). Check the preview, then install or follow the modpack.",
  inputLabel: "Modpack link",
  inputPlaceholder: "https://modrinth.com/…, https://www.curseforge.com/… or …#petalfall-key=…",
  submit: "Check link",
  resolving: "Checking link…",
  cancel: "Cancel",

  error: {
    not_url: "Enter a valid link",
    not_https: "Only HTTPS links are supported",
    unknown_host:
      "Only modpack links from Modrinth and CurseForge, and server modpack subscription links ending in #petalfall-key=…, are supported. If the link from the server owner doesn't have this part, please ask them for the full link",
    not_modpack: "This link doesn't lead to a modpack page",
    unrecognized: "Couldn't recognize this modpack link",
    bad_pack_hash: "The modpack hash in the link isn't in a valid format",
    signed_subscription: `This link needs a newer version of ${APP_NAME_EN}`,
  },
  resolveFailed: "Couldn't check the modpack link",

  existingTitle: "There's already an instance of this modpack",
  existingBody: (name: string) => `The instance “${name}” is already linked to this modpack. Use it to follow the modpack, or create a new instance.`,
  existingMultiBody: (count: number) => `${count} instances are already linked to this modpack. Choose one of them to follow the modpack, or create a new instance.`,
  existingSelectLabel: "Choose an existing instance",
  followExisting: "Use existing instance",
  createNew: "Create new instance",

  factsTitle: "Subscription details to check",
  kvProjectId: "Project ID",
  kvCreatedAt: "Created",
  kvDownloads: "Downloads",
  kvAuthor: "Author",
  kvMembers: "Team members",
  kvOrganization: "Organization",
  kvFullUrl: "Full URL",
  kvVersion: "Version in link",
  slugNotice: "The project ID was looked up from a short name in this link. Please check with the server owner that the details shown here match.",
  hashMismatchTitle: "This version was changed after release",
  hashMismatchBody: "The modpack hash in the link doesn't match the file the platform currently provides, so the installation was stopped. Please check with the person who gave you the link.",
  hashPendingNote: "This link includes a modpack hash, which will be checked after the modpack is downloaded.",
  hashPendingExistingNote:
    "This link includes a modpack hash prefix, which will be checked against the hash from the platform when the update plan is read. To check the full modpack hash after the download, choose “Create new instance”.",
  requestedHashPending: (hash: string) => `Modpack hash prefix from the subscription link: ${hash} (will be checked when you view the update plan)`,
  requestedHashMismatchBody:
    "The modpack hash in the link doesn't match the file the platform currently provides, so the in-place update to this version was stopped. Please check with the person who gave you the link.",
  planHashUnverifiableTitle: "The modpack hash in the link can't be checked before updating",
  planHashUnverifiableBody: (hash: string) =>
    `This link requires checking the modpack hash prefix ${hash}, but the platform didn't provide a SHA-512 hash for the update plan. To have it checked automatically after the download, import the modpack with “Create new instance” instead.`,
  subscribedVersionLoading: "Reading the version specified in the link…",
  subscribedVersionMissing:
    "The version specified in the link wasn't found in the version list, so it can't be checked and installed from the original link. To install another version, choose it above.",
  followAutoNote: "After the installation, you'll be asked whether to turn on automatic updates before launch.",
  followPromptNote: "The version specified in the link will be installed, with updates set to “Notify”.",
} satisfies Copy<typeof zh.PACK_LINK_COPY>;

export const REVOCATION_COPY = {
  label: "Security list",
  updatedAt: (date: string) => `Security list updated on ${date}`,
  notFetched: "Security list not downloaded yet",
  serial: (serial: number) => `Serial ${serial}`,
  loadFailed: "Couldn't read the security list status",
} satisfies Copy<typeof zh.REVOCATION_COPY>;
