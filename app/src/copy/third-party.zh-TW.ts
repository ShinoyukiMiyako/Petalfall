// 第三方文字经过滤后的说法的繁体中文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./third-party.zh-CN";

const AUTHORED = "作者寫的名稱";

export const THIRD_PARTY_COPY = {
  hidden: "已隱藏可疑內容",
  hiddenWhy: "此處文字含有 Microsoft 登入網址或登入代碼，已隱藏。他人提供的登入代碼都是詐騙。",
  authored: AUTHORED,
  authoredText: (text: string) => `${text}（${AUTHORED}）`,
  authoredWhy: "名稱中冒充他人的字樣已遮蔽。",
  authoredDescription: "作者寫的說明",
  authoredDescriptionWhy: "說明中冒充他人的字樣已遮蔽。",
  commandWhy: "此處文字提到了系統命令。請勿依他人要求執行命令。",
} satisfies Copy<typeof zh.THIRD_PARTY_COPY>;
