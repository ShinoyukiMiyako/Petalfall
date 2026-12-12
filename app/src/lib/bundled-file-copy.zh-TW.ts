// 随产物分发的文件读不出来时的说法的繁体中文（台湾）译表。

import type * as zh from "./bundled-file-copy.zh-CN";
import type { Copy } from "./i18n";

export const BUNDLED_FILE_COPY = {
  name: {
    license: "授權條款全文",
    additionalTerms: "附加條款",
    assetLicense: "素材授權",
    thirdPartyLicenses: "第三方授權清單",
    usageNotice: "使用須知",
    privacyNotice: "隱私說明",
  },
  message: (name: string, reason: string) => `無法讀取${name}：${reason}`,
  requestFailed: (url: string, detail: string) => `對 ${url} 的請求失敗：${detail}`,
  badStatus: (url: string, status: number) => `${url} 傳回 ${status}`,
  parseFailed: (url: string, detail: string) => `${url} 解析失敗：${detail}`,
  badNoticeHead: "檔案開頭應為一行「# 標題」，下一行為「版本：N」（N 為從 1 起的整數）",
} satisfies Copy<typeof zh.BUNDLED_FILE_COPY>;
