// 整合包平台来源文案的繁体中文译表。

import type { Platform } from "../domain/types";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import type * as zh from "./pack-source.zh-CN";
import { PLATFORM_NAME } from "./platform-name";

export const UNREACHABLE_TEXT = {
  key_unusable: (platform: Platform) => `無法連線到 ${PLATFORM_NAME[platform]}，更新${APP_NAME_ZH_TW}後可能恢復`,
  rate_limited: (platform: Platform) => `${PLATFORM_NAME[platform]} 請求過於頻繁，請稍後重試`,
  server_error: (platform: Platform) => `${PLATFORM_NAME[platform]} 服務暫時無法使用，請稍後重試`,
  incomplete: (platform: Platform) => `無法完整讀取 ${PLATFORM_NAME[platform]} 的版本資訊，請稍後重試`,
  network: (platform: Platform) => `無法連線到 ${PLATFORM_NAME[platform]}`,
} satisfies Copy<typeof zh.UNREACHABLE_TEXT>;

export const FILE_UNAVAILABLE_TEXT = {
  malware: "此版本引用了平台上被標記為惡意程式碼的檔案，無法更新",
  withdrawn: "此版本引用了平台上已下架或封存的檔案，無法更新",
  missing: "此版本引用了平台上已不存在的檔案，無法更新",
  unusable: "此版本引用了平台上已無法使用的檔案，無法更新",
} satisfies Copy<typeof zh.FILE_UNAVAILABLE_TEXT>;

export const platformMalwareText = "平台已將目前版本標記為惡意程式碼。請勿繼續使用此版本，並盡快切換至其他版本或停用相關模組。";

export const PACK_SOURCE_COPY = {
  platformName: (platform: Platform) => PLATFORM_NAME[platform],
  viewOnPlatform: (platform: Platform) => `在 ${PLATFORM_NAME[platform]} 上檢視`,
  checkFailed: (platform: Platform) => `無法連線到 ${PLATFORM_NAME[platform]}`,
  currentMissing: (platform: Platform) => `在 ${PLATFORM_NAME[platform]} 上找不到目前版本`,
  takenDownTitle: (platform: Platform) => `目前版本已由 ${PLATFORM_NAME[platform]} 下架`,
  contentChangedBody: (platform: Platform) => `${PLATFORM_NAME[platform]} 上此版本的檔案與匯入時不一致。以此版本為目標的操作需要再次確認。`,
  unlisted: (platform: Platform) => `目前版本已不在 ${PLATFORM_NAME[platform]} 的版本清單中`,
  pausedDelisted: (platform: Platform) => `目前版本已由 ${PLATFORM_NAME[platform]} 下架`,
  platformMalwareTitle: "平台已將目前版本標記為惡意程式碼",
  platformMalwareBody: platformMalwareText,
  platformMalwareLaunched: "如已使用此版本啟動過遊戲，請變更 Microsoft 帳號的密碼並登出所有裝置，檢查其他常用帳號，並使用防毒軟體掃描此電腦。",
} satisfies Copy<typeof zh.PACK_SOURCE_COPY>;

export const PACK_UPDATE_BLOCKED_COPY = {
  reupdate: "重新更新",
  restrictedOn: `已開啟「自動下載受限的 CurseForge 檔案」。清單中只保留${APP_NAME_ZH_TW}無法直接下載的檔案。如清單是在開啟此項之前產生的，點選「重新更新」將再次嘗試。`,
  restrictedOff: `在「設定 > ${SETTINGS_SECTION_LABEL.download}」中開啟「自動下載受限的 CurseForge 檔案」後，重新更新時${APP_NAME_ZH_TW}將先嘗試直接下載。`,
} satisfies Copy<typeof zh.PACK_UPDATE_BLOCKED_COPY>;
