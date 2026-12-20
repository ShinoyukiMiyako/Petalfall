// 图形原语自带文字的繁体中文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const SPINNER_COPY = {
  loading: "載入中",
} satisfies Copy<typeof zh.SPINNER_COPY>;
