// 随产物分发的文件读不出来时的说法的英文译表。

import type * as zh from "./bundled-file-copy.zh-CN";
import type { Copy } from "./i18n";

export const BUNDLED_FILE_COPY = {
  name: {
    license: "the full license",
    additionalTerms: "the additional terms",
    assetLicense: "the asset license",
    thirdPartyLicenses: "the third-party license list",
    usageNotice: "the Usage Notice",
    privacyNotice: "the Privacy Notice",
  },
  message: (name: string, reason: string) => `Couldn't read ${name}: ${reason}`,
  requestFailed: (url: string, detail: string) => `${url} couldn't be requested: ${detail}`,
  badStatus: (url: string, status: number) => `${url} returned ${status}`,
  parseFailed: (url: string, detail: string) => `${url} couldn't be parsed: ${detail}`,
  badNoticeHead: "The file should start with a “# title” line, followed by a version line with a whole number from 1 up",
} satisfies Copy<typeof zh.BUNDLED_FILE_COPY>;
