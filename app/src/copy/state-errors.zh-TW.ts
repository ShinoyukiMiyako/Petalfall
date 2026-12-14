// 状态容器报给玩家的错的繁体译表，与 state-errors.zh-CN.ts 同名同形。

import type { Copy } from "../lib/i18n";
import type * as zh from "./state-errors.zh-CN";

export const STATE_ERROR_COPY = {
  modsInUse: (instance) => `「${instance}」的遊戲正在執行，模組檔案使用中`,
  completingFiles: (instance) => `「${instance}」正在補齊檔案`,
  gameRunning: (instance) => `「${instance}」的遊戲正在執行，請先結束遊戲`,
  gameRunningBackup: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再備份`,
  gameRunningRestore: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再還原`,
  gameRunningExport: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再匯出`,
  gameRunningImportWorlds: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再匯入存檔`,
  gameRunningCopyWorlds: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再複製存檔`,
  gameRunningSwitchIsolation: (instance) => `「${instance}」的遊戲正在執行，請結束遊戲後再切換版本隔離`,
  noModpackBackup: (instance) => `實例 ${instance} 沒有可回復的整合包備份`,
  stopTimeout: (seconds) => `遊戲處理程序未在 ${seconds} 秒內結束`,
  cancelTimeout: (instance, count) => `「${instance}」有 ${count} 個任務未能及時取消`,
  enqueueFailed: (failures) => `${failures.length} 個實例無法加入下載佇列：${failures.map((f) => `「${f.instance}」${f.reason}`).join("；")}`,
  skinServiceDown: "皮膚服務暫時無法使用，請稍後重試",
  autoBackupRaw: (world, message) => `${world}：${message}`,
} satisfies Copy<typeof zh.STATE_ERROR_COPY>;
