// 整合包就地更新里状态层也要写的几句的英文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./modpack-sync.zh-CN";

export const MODPACK_SYNC_COPY = {
  versionUnknown: "Unknown version",
  unlinkedToast: (n: number) => (n === 1 ? "1 file didn't match the records and was left unchanged" : `${n} files didn't match the records and were left unchanged`),
  cleared: "Modpack backups cleared",
} satisfies Copy<typeof zh.MODPACK_SYNC_COPY>;
