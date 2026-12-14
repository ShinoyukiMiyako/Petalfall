// 实例状态的文案（繁体中文）。出处与用途的说明见 instance-state.zh-CN.ts。

import { formatBytes } from "../domain/format";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./instance-state.zh-CN";

export const INCOMPLETE_COPY = {
  markerUnreadable: ({ path, cause }) => `無法讀取未完成標記（${path}）：${cause}`,
  unknown: (message) => (message === null ? "上次安裝或補齊檔案未完成，檔案不完整" : `上次安裝或補齊檔案未完成：${message}`),
  modpack: "整合包匯入未完成，請刪除此實例後重新匯入",
  install: {
    pending: `安裝未完成：${APP_NAME_ZH_TW}關閉時中斷`,
    cancelled: "安裝已取消，檔案不完整",
    failed: (message) => (message === null ? "安裝未完成" : `安裝未完成：${message}`),
  },
  repair: {
    pending: `補齊檔案未完成：${APP_NAME_ZH_TW}關閉時中斷`,
    cancelled: "補齊檔案已取消，檔案仍不完整",
    failed: (message) => (message === null ? "補齊檔案未完成" : `補齊檔案未完成：${message}`),
  },
} satisfies Copy<typeof zh.INCOMPLETE_COPY>;

export const BROKEN_COPY = {
  missingJson: "缺少版本 JSON",
  parse: ({ cause }) => `版本 JSON 已損毀：${cause}`,
  unreadable: ({ path, cause }) => `無法讀取版本 JSON（${path}）：${cause}`,
} satisfies Copy<typeof zh.BROKEN_COPY>;

export const UNREPAIRABLE_COPY = {
  noRecord: {
    missingJson: "缺少版本 JSON，且未記錄原先安裝的內容",
    parse: ({ cause }) => `版本 JSON 已損毀（${cause}），且未記錄原先安裝的內容`,
  },
  withRename: (reason, name) => `${reason}。資料夾中有名為 ${name}.json 的版本檔案，將實例重新命名為 ${name} 後即可辨識`,
  unknownLoader: {
    marker: (loader) => `無法辨識未完成標記中的載入器 ${loader}`,
    record: (loader) => `無法辨識安裝記錄中的載入器 ${loader}`,
  },
  modpack: "整合包匯入未完成，缺少的模組與設定檔無法透過補齊檔案補回。請刪除此實例後重新匯入",
} satisfies Copy<typeof zh.UNREPAIRABLE_COPY>;

export const REPAIR_REFUSED_COPY = {
  sentence: (id, reason) => `實例「${id}」無法補齊：${reason}`,
  externalLoader: (loader) => `已安裝 ${loader}。重新安裝只支援 Fabric、Quilt、Forge、NeoForge 與單獨安裝的 OptiFine 正式版，該載入器將會遺失`,
  noLoader: "未安裝載入器，不需要重新安裝",
  loaderVersion: (loader) => `無法讀取 ${loader} 的版本號碼，不能依原樣重新安裝`,
  gameVersion: "無法讀取遊戲版本號碼，不能依原樣重新安裝",
} satisfies Copy<typeof zh.REPAIR_REFUSED_COPY>;

export const CURRENT_UNKNOWN_COPY = {
  loaderVersion: (loader) => `無法讀取 ${loader} 的版本號碼`,
  gameVersion: "無法辨識遊戲版本號碼",
} satisfies Copy<typeof zh.CURRENT_UNKNOWN_COPY>;

export const DELETE_INSTANCE_COPY = {
  title: (name) => `刪除「${name}」？`,
  worldsLead: "實例資料夾將移至資源回收筒，其中的 ",
  worldsCount: (n) => `${n} 個存檔`,
  worldsTail: (bytes) => `（共 ${formatBytes(bytes)}）也將一併刪除：`,
  backupHint: "如需保留存檔，請先在總覽的存檔選單中選擇「備份存檔」。",
  backupsKeptLead: (count) => `這些存檔已有 ${count} 份備份，保留在 `,
  backupsKeptTail: "，不會隨實例刪除。刪除後可在其他實例的存檔卡片中選擇「從備份還原」。",
  backupsLeftLead: (count) => `此實例以前的存檔仍有 ${count} 份備份，保留在 `,
  noWorlds: "此實例沒有存檔。實例資料夾、模組與設定檔將一併移至資源回收筒。",
  pendingTask: "將先取消正在進行的安裝任務。",
  confirmLabel: (worlds) => (worlds > 0 ? `刪除實例和 ${worlds} 個存檔` : "刪除實例"),
  previewLoading: "正在清點將一併刪除的存檔…",
  previewFailed: (reason) => `無法清點將隨實例一併刪除的存檔，此次無法刪除：${reason}`,
  close: "關閉",
} satisfies Copy<typeof zh.DELETE_INSTANCE_COPY>;

export const DELETE_BLOCKED_COPY = {
  title: (name) => `無法刪除「${name}」`,
  body: (named, total) =>
    `實例${named.map((name) => `「${name}」`).join("")}${total > named.length ? `等 ${total} 個` : ""}依賴它。請先刪除依賴它的實例`,
  sentence: (title, body) => `${title}：${body}。`,
} satisfies Copy<typeof zh.DELETE_BLOCKED_COPY>;

export const MODPACK_REIMPORT_COPY = {
  reimport: "重新匯入",
  menuReimport: "重新匯入整合包",
  delete: "刪除",
  deleteInstance: "刪除實例",
  note: "整合包匯入未完成，缺少的模組與設定檔無法透過補齊檔案補回。請刪除此實例後重新匯入。",
} satisfies Copy<typeof zh.MODPACK_REIMPORT_COPY>;

export const REPAIR_EXIT_COPY = {
  rescan: "重新掃描",
  rename: (name) => `重新命名為「${name}」`,
  unreadableHint: "請關閉佔用該檔案的程式或修正讀取權限，重新掃描後即可恢復。",
  unreadablePendingHint: "請關閉佔用該檔案的程式或修正讀取權限，然後重新掃描。掃描後需要再修復一次。",
} satisfies Copy<typeof zh.REPAIR_EXIT_COPY>;

export const INSTANCE_IN_USE_COPY = {
  reason: (user) => `實例「${user}」正在使用它`,
  rename: (user) => `實例「${user}」正在使用它，結束後才能重新命名`,
  repair: (user) => `實例「${user}」正在使用它，結束後才能補齊檔案`,
  reinstallLoader: (user) => `實例「${user}」正在使用它，結束後才能重新安裝載入器`,
  delete: (user) => `實例「${user}」正在使用它，結束後才能刪除`,
  launch: (user) => `實例「${user}」正在使用它，結束後才能啟動`,
  move: (user) => `實例「${user}」正在使用它，結束後才能移動`,
  modpackUpdate: (user) => `實例「${user}」正在使用它，結束後才能更新整合包`,
  upgrade: (user) => `實例「${user}」正在使用它，結束後才能升級`,
  addLoader: (user) => `實例「${user}」正在使用它，結束後才能安裝載入器`,
} satisfies Copy<typeof zh.INSTANCE_IN_USE_COPY>;

/** 接在「正在」之后。 */
export const BASE_ACTIVITY_LABEL = {
  installing: "安裝",
  repairing: "補齊檔案",
  renaming: "重新命名",
  deleting: "刪除",
  launching: "啟動",
  running: "執行",
  moving: "移動到其他遊戲目錄",
  upgrading: "升級遊戲版本",
} satisfies Copy<typeof zh.BASE_ACTIVITY_LABEL>;

export const BASE_BUSY_COPY = {
  repair: (base, activity) => `它依賴的實例「${base}」正在${activity}，結束後才能補齊檔案`,
  reinstallLoader: (base, activity) => `它依賴的實例「${base}」正在${activity}，結束後才能重新安裝載入器`,
  move: (base, activity) => `它依賴的實例「${base}」正在${activity}，結束後才能移動`,
  modpackUpdate: (base, activity) => `它依賴的實例「${base}」正在${activity}，結束後才能更新整合包`,
} satisfies Copy<typeof zh.BASE_BUSY_COPY>;

export const INSTANCE_LOCK_REASON = {
  running: "遊戲正在執行，請先結束遊戲",
  runningMods: "遊戲正在執行，模組檔案使用中",
  installing: "實例正在補齊檔案",
  renameRunning: "遊戲正在執行，結束後才能重新命名",
  renameInstalling: "安裝任務正在寫入此實例的資料夾",
  moveRunning: "遊戲正在執行，結束後才能移動",
  moveInstalling: "安裝任務正在寫入此實例的資料夾，完成後才能移動",
  cloneRunning: "遊戲正在執行，結束後才能複製",
  cloneInstalling: "安裝任務正在寫入此實例的資料夾，完成後才能複製",
  upgradeRunning: "遊戲正在執行，結束後才能升級",
  upgradeInstalling: "安裝任務正在寫入此實例的資料夾，完成後才能升級",
  addLoaderRunning: "遊戲正在執行，結束後才能安裝載入器",
  addLoaderInstalling: "安裝任務正在寫入此實例的資料夾，完成後才能安裝載入器",
  repairInProgress: "進行中",
  modifying: {
    rename: "正在變更此實例的模組、資源或設定，完成後才能重新命名",
    repair: "正在變更此實例的模組、資源或設定，完成後才能補齊檔案",
    reinstallLoader: "正在變更此實例的模組、資源或設定，完成後才能重新安裝載入器",
    delete: "正在變更此實例的模組、資源或設定，完成後才能刪除",
    move: "正在變更此實例的模組、資源或設定，完成後才能移動",
    modpackUpdate: "正在變更此實例的模組、資源或設定，完成後才能更新整合包",
    clone: "正在變更此實例的模組、資源或設定，完成後才能複製",
    upgrade: "正在變更此實例的模組、資源或設定，完成後才能升級",
    addLoader: "正在變更此實例的模組、資源或設定，完成後才能安裝載入器",
  },
  backingUp: {
    rename: "正在備份或還原此實例的存檔，完成後才能重新命名",
    repair: "正在備份或還原此實例的存檔，完成後才能補齊檔案",
    reinstallLoader: "正在備份或還原此實例的存檔，完成後才能重新安裝載入器",
    delete: "正在備份或還原此實例的存檔，完成後才能刪除",
    move: "正在備份或還原此實例的存檔，完成後才能移動",
    modpackUpdate: "正在備份或還原此實例的存檔，完成後才能更新整合包",
    clone: "正在備份或還原此實例的存檔，完成後才能複製",
    upgrade: "正在備份或還原此實例的存檔，完成後才能升級",
    addLoader: "正在備份或還原此實例的存檔，完成後才能安裝載入器",
  },
  moving: {
    mods: "實例正在移動到其他遊戲目錄，完成後才能變更模組",
    rename: "實例正在移動到其他遊戲目錄，完成後才能重新命名",
    repair: "實例正在移動到其他遊戲目錄，完成後才能補齊檔案",
    reinstallLoader: "實例正在移動到其他遊戲目錄，完成後才能重新安裝載入器",
    delete: "實例正在移動到其他遊戲目錄，完成後才能刪除",
    move: "實例正在移動到其他遊戲目錄",
    modpackUpdate: "實例正在移動到其他遊戲目錄，完成後才能更新整合包",
    clone: "實例正在移動到其他遊戲目錄，完成後才能複製",
    upgrade: "實例正在移動到其他遊戲目錄，完成後才能升級",
    addLoader: "實例正在移動到其他遊戲目錄，完成後才能安裝載入器",
  },
  cloning: {
    mods: "正在複製此實例，完成後才能變更模組",
    rename: "正在複製此實例，完成後才能重新命名",
    repair: "正在複製此實例，完成後才能補齊檔案",
    reinstallLoader: "正在複製此實例，完成後才能重新安裝載入器",
    delete: "正在複製此實例，完成後才能刪除",
    move: "正在複製此實例，完成後才能移動",
    modpackUpdate: "正在複製此實例，完成後才能更新整合包",
    upgrade: "正在複製此實例，完成後才能升級",
    addLoader: "正在複製此實例，完成後才能安裝載入器",
  },
} satisfies Copy<typeof zh.INSTANCE_LOCK_REASON>;

export const MODPACK_FALLBACK_NAME: Copy<typeof zh.MODPACK_FALLBACK_NAME> = "整合包";
