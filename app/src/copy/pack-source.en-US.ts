// 整合包平台来源文案的英文译表。

import type { Platform } from "../domain/types";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.en-US";
import type * as zh from "./pack-source.zh-CN";
import { PLATFORM_NAME } from "./platform-name";

export const UNREACHABLE_TEXT = {
  key_unusable: (platform: Platform) => `Couldn't connect to ${PLATFORM_NAME[platform]}. Updating ${APP_NAME_EN} may fix this`,
  rate_limited: (platform: Platform) => `Too many requests to ${PLATFORM_NAME[platform]}. Try again later`,
  server_error: (platform: Platform) => `${PLATFORM_NAME[platform]} is temporarily unavailable. Try again later`,
  incomplete: (platform: Platform) => `Couldn't read all the version information from ${PLATFORM_NAME[platform]}. Try again later`,
  network: (platform: Platform) => `Couldn't connect to ${PLATFORM_NAME[platform]}`,
} satisfies Copy<typeof zh.UNREACHABLE_TEXT>;

export const FILE_UNAVAILABLE_TEXT = {
  malware: "Couldn't update: this version uses a file that the platform has flagged as malicious",
  withdrawn: "Couldn't update: this version uses a file that was withdrawn or archived on the platform",
  missing: "Couldn't update: this version uses a file that no longer exists on the platform",
  unusable: "Couldn't update: this version uses a file that's no longer available on the platform",
} satisfies Copy<typeof zh.FILE_UNAVAILABLE_TEXT>;

export const platformMalwareText =
  "The platform has flagged the current version as malicious. Stop using this version, and switch to another version or disable the mods involved as soon as possible.";

export const PACK_SOURCE_COPY = {
  platformName: (platform: Platform) => PLATFORM_NAME[platform],
  viewOnPlatform: (platform: Platform) => `View on ${PLATFORM_NAME[platform]}`,
  checkFailed: (platform: Platform) => `Couldn't connect to ${PLATFORM_NAME[platform]}`,
  currentMissing: (platform: Platform) => `The current version wasn't found on ${PLATFORM_NAME[platform]}`,
  takenDownTitle: (platform: Platform) => `The current version was withdrawn from ${PLATFORM_NAME[platform]}`,
  contentChangedBody: (platform: Platform) =>
    `The files for this version on ${PLATFORM_NAME[platform]} don't match what was imported. Actions that target this version need to be confirmed again.`,
  unlisted: (platform: Platform) => `The current version is no longer in the version list on ${PLATFORM_NAME[platform]}`,
  pausedDelisted: (platform: Platform) => `The current version was withdrawn from ${PLATFORM_NAME[platform]}`,
  platformMalwareTitle: "The platform has flagged the current version as malicious",
  platformMalwareBody: platformMalwareText,
  platformMalwareLaunched:
    "If the game has been launched with this version, please change your Microsoft account password and sign out on all devices, check the other accounts you use, and run an antivirus scan of this computer.",
} satisfies Copy<typeof zh.PACK_SOURCE_COPY>;

export const PACK_UPDATE_BLOCKED_COPY = {
  reupdate: "Update again",
  restrictedOn: `“Download restricted CurseForge files automatically” is on. Only files that ${APP_NAME_EN} can't download directly stay on this list. If the list was created before this setting was turned on, choose “Update again” to try once more.`,
  restrictedOff: `After “Download restricted CurseForge files automatically” is turned on in Settings > ${SETTINGS_SECTION_LABEL.download}, ${APP_NAME_EN} will try a direct download first when you update again.`,
} satisfies Copy<typeof zh.PACK_UPDATE_BLOCKED_COPY>;
