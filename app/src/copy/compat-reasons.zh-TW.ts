// 落位判定对不上或拿不准的原因（繁体中文）。出处与用途的说明见 compat-reasons.zh-CN.ts。

import type { Copy } from "../lib/i18n";
import type * as zh from "./compat-reasons.zh-CN";

export const COMPAT_REASON_COPY = {
  noModLoader: "此實例未安裝模組載入器",
  loaderMismatch: (needed, installed) => `需要 ${needed.join("/")}，此實例安裝的是 ${installed.join("/")}`,
  gameVersionMismatch: (mcVersion) => `不支援 Minecraft ${mcVersion}`,
  noVersions: "此專案目前沒有可用的版本",
  loadersUnlisted: "平台未標註此版本支援的載入器",
  gameVersionsUnlisted: "平台未標註此版本支援的 Minecraft 版本",
  instanceVersionUnknown: "無法辨識此實例的 Minecraft 版本，無法確認是否相容",
} satisfies Copy<typeof zh.COMPAT_REASON_COPY>;
