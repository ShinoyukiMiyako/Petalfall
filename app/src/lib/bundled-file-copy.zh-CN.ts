// 随产物分发的文件读不出来时的说法的简体中文源表。只放文字：字符串，或只做插值的函数。

import type { BundledFile } from "./bundled-file";

export const BUNDLED_FILE_COPY = {
  /** 对各份文件的称呼，与读失败提示的标题同一个说法。 */
  name: {
    license: "协议全文",
    additionalTerms: "附加条款",
    assetLicense: "素材许可",
    thirdPartyLicenses: "第三方许可清单",
    usageNotice: "使用须知",
    privacyNotice: "隐私说明",
  } satisfies Readonly<Record<BundledFile, string>>,
  /** 带称呼的整句。 */
  message: (name: string, reason: string) => `无法读取${name}：${reason}`,
  requestFailed: (url: string, detail: string) => `${url} 请求失败：${detail}`,
  badStatus: (url: string, status: number) => `${url} 返回 ${status}`,
  parseFailed: (url: string, detail: string) => `${url} 解析失败：${detail}`,
  badNoticeHead: "文首应为一行「# 标题」，下一行为「版本：N」（N 为从 1 起的整数）",
} as const;
