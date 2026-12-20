// 第三方文字经过滤后的说法的英文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./third-party.zh-CN";

export const THIRD_PARTY_COPY = {
  hidden: "Suspicious content hidden",
  hiddenWhy: "This text contained a Microsoft sign-in address or a sign-in code, so it was hidden. Sign-in codes given to you by someone else are always a scam.",
  authored: "Named by the author",
  authoredText: (text: string) => `${text} (named by the author)`,
  authoredWhy: "Words in this name that impersonate others are masked.",
  authoredDescription: "Written by the author",
  authoredDescriptionWhy: "Words in this description that impersonate others are masked.",
  commandWhy: "This text mentions a system command. Never run commands just because someone tells you to.",
} satisfies Copy<typeof zh.THIRD_PARTY_COPY>;
