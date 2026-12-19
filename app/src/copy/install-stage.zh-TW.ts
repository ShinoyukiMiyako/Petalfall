// 还没装好的实例的说法的繁体中文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./install-stage.zh-CN";

const PROGRESS_WHERE = "進度可在下載任務中檢視。";

export const INSTALL_STAGE_COPY = {
  title: "安裝完成後可用",
  running: (taskTitle: string) => `正在${taskTitle}。${PROGRESS_WHERE}`,
  queued: `安裝任務排隊中，前面的任務完成後將自動開始。${PROGRESS_WHERE}`,
  overviewAfter: "安裝完成後，此處將顯示存檔、模組與實例資訊。",
  landing: "安裝任務已結束，正在重新整理實例清單…",
  failedTitle: { create: "安裝失敗", modpack: "匯入失敗" },
  retry: "重試",
  viewBlocked: "檢視這些檔案",
  viewTasks: "檢視下載任務",
} satisfies Copy<typeof zh.INSTALL_STAGE_COPY>;
