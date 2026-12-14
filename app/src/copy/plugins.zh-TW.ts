// 插件系统多处共用文案的繁体中文译表。

import type { Copy } from "../lib/i18n";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type * as zh from "./plugins.zh-CN";

const SCREENED_RUN_COMMAND = "此處文字提到執行命令。請勿依第三方的提示執行命令，或將內容貼到「執行」對話方塊。";

export const PLUGIN_COPY = {
  thirdParty: "第三方",
  notifyTitle: (name: string) => `外掛「${name}」`,
  urlConfirmTitle: (name: string) => `開啟外掛「${name}」提供的連結？`,
  urlConfirmBody: "將在瀏覽器中開啟以下網址：",
  urlConfirmAction: "開啟",
  screenedDeviceCode: "此處文字疑似引導輸入 Microsoft 登入代碼，已隱藏。請勿輸入他人提供的代碼。",
  screenedDeviceCodeNotice: "此處文字疑似引導輸入 Microsoft 登入代碼，已隱藏。請勿輸入他人提供的代碼",
  screenedRunCommand: SCREENED_RUN_COMMAND,
  screenedRunCommandNotice: (text: string) => `${SCREENED_RUN_COMMAND}${text}`,
  installWarning: `外掛無法透過${APP_NAME_ZH_TW}讀取已登入的帳號。請勿在任何外掛中輸入密碼，也不要依外掛的提示到別處輸入代碼或執行命令。`,
  commandFailed: (name: string) => `外掛「${name}」的命令執行失敗`,
  // 后端给的原因是简体中文，不写出来
  manifestUnreadable: (_reason: string) => "無法讀取外掛資訊清單，外掛的檔案可能已遺失或損毀",
  disabled: {
    crashed: (name: string) => `外掛「${name}」多次發生錯誤，已停用`,
    revoked_malicious: (name: string) => `外掛「${name}」已被標記為惡意外掛，已停用`,
    revoked_defect: (name: string) => `外掛「${name}」存在缺陷，已停用`,
    runtime_off: () => "外掛執行階段已從遠端停用",
  },
} satisfies Copy<typeof zh.PLUGIN_COPY>;
