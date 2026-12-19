// 读取其他启动器版本设置的入口与弹窗，文案的繁体中文译表。

import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./launcher-settings-copy.zh-CN";

export const LAUNCHER_SETTINGS_COPY = {
  entry: "讀取 PCL、HMCL 版本設定",
  intro: `將 PCL、HMCL 中為各版本單獨設定的版本隔離、最大記憶體、Java、JVM 參數與視窗設定，寫入目前遊戲目錄中同名實例的設定。已在${APP_NAME_ZH_TW}中變更過的項目保持不變。`,
  reading: "正在讀取版本設定…",
  retry: "重試",
  listLabel: "各實例的版本設定",
  emptyTitle: "目前遊戲目錄中沒有 PCL 或 HMCL 的版本設定",
  emptyBody: "如需讀取其他遊戲目錄，請先切換遊戲目錄。",
  writes: (n: number) => `將寫入 ${n} 項`,
  upToDate: "無需寫入",
  kept: (fields: readonly string[]) => `已保留${APP_NAME_ZH_TW}中的設定：${fields.join("、")}`,
  ignoredTitle: "以下設定不會移轉",
  ignoredItem: (key: string, reason: string) => `${key}：${reason}`,
  unreadable: "無法讀取",
  on: "開啟",
  off: "關閉",
  resolution: (width: number, height: number) => `${width} × ${height}`,
  cancel: "取消",
  submit: "寫入設定",
  nothingToWrite: "沒有需要寫入的設定",
  applied: (n: number) => `已寫入 ${n} 個實例的設定`,
} satisfies Copy<typeof zh.LAUNCHER_SETTINGS_COPY>;
