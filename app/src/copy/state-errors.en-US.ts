// 状态容器报给玩家的错的英文译表，与 state-errors.zh-CN.ts 同名同形。

import type { Copy } from "../lib/i18n";
import type * as zh from "./state-errors.zh-CN";

/** 后端错误的正文自带句号，列举里分号之前不要它。 */
const listed = (reason: string): string => reason.replace(/\.$/, "");

export const STATE_ERROR_COPY = {
  modsInUse: (instance) => `“${instance}” is running, so its mod files are in use`,
  completingFiles: (instance) => `“${instance}” is downloading missing files`,
  gameRunning: (instance) => `“${instance}” is running. Stop the game first`,
  gameRunningBackup: (instance) => `“${instance}” is running. Exit the game before backing up`,
  gameRunningRestore: (instance) => `“${instance}” is running. Exit the game before restoring`,
  gameRunningExport: (instance) => `“${instance}” is running. Exit the game before exporting`,
  gameRunningImportWorlds: (instance) => `“${instance}” is running. Exit the game before importing worlds`,
  gameRunningCopyWorlds: (instance) => `“${instance}” is running. Exit the game before copying worlds`,
  gameRunningSwitchIsolation: (instance) => `“${instance}” is running. Exit the game before changing version isolation`,
  noModpackBackup: (instance) => `The instance ${instance} has no modpack backup to roll back to`,
  stopTimeout: (seconds) => `The game process didn't end within ${seconds} seconds`,
  cancelTimeout: (instance, count) => `${count} ${count === 1 ? "task" : "tasks"} for “${instance}” couldn't be canceled in time`,
  enqueueFailed: (failures) =>
    `${failures.length} ${failures.length === 1 ? "instance" : "instances"} couldn't be added to the download queue. ${failures.map((f) => `“${f.instance}”: ${listed(f.reason)}`).join("; ")}`,
  skinServiceDown: "The skin service is temporarily unavailable. Try again later",
  autoBackupRaw: (world, message) => `${world}: ${message}`,
} satisfies Copy<typeof zh.STATE_ERROR_COPY>;
