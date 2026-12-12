// 整合包就地更新里状态层也要写的几句的繁体中文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./modpack-sync.zh-CN";

export const MODPACK_SYNC_COPY = {
  versionUnknown: "版本未知",
  unlinkedToast: (n: number) => `${n} 個檔案與記錄不一致，未做變更`,
  cleared: "已清除整合包備份",
} satisfies Copy<typeof zh.MODPACK_SYNC_COPY>;
