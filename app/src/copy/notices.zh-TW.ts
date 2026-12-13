// 通知、动作失败的标题与确认对话框文案的繁体中文译表。

import type { AssetEffect } from "../ipc/launch";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import { joinMixed, REINSTALL_LOADER_LABEL } from "./common";
import type * as zh from "./notices.zh-CN";

const ASSET_EFFECT: Readonly<Record<AssetEffect, string>> = { glyphs: "中文顯示為方塊", language: "介面變為英文", sound: "沒有聲音" };

// ---------------------------------------------------------------- 通知目录

export const TOAST_COPY = {
  crashed: (name: string) => `「${name}」已崩潰`,
  launchFailed: (name: string) => `「${name}」啟動失敗`,
  stopFailed: "無法結束遊戲處理程序",
  modRemoved: (name: string) => `已移除 ${name}`,
  modsEnabled: (count: number) => `已啟用 ${count} 個模組`,
  modsDisabled: (count: number) => ({ title: `已停用 ${count} 個模組`, body: "檔案名稱後已加上 .disabled" }),
  modsEnableFailed: (count: number) => `${count} 個模組啟用失敗`,
  modsDisableFailed: (count: number) => `${count} 個模組停用失敗`,
  modAdded: (fileName: string) => `已新增 ${fileName}`,
  modsAdded: (count: number) => `已新增 ${count} 個模組`,
  modsAddFailed: (added: number, failed: number) => (added === 0 ? `${failed} 個模組新增失敗` : `已新增 ${added} 個模組，${failed} 個新增失敗`),
  modsRemoved: (count: number) => `已移除 ${count} 個模組`,
  modsRemoveFailed: (count: number) => `${count} 個模組移除失敗`,
  mixedReasons: "原因各不相同",
  updateIgnored: (name: string) => ({ title: `已忽略 ${name} 的更新`, body: "檢查更新時將略過此項目，可在「更多動作」選單中恢復" }),
  updateRestored: (name: string) => `已恢復檢查 ${name} 的更新`,
  versionLocked: (name: string) => ({ title: `已鎖定 ${name} 的版本`, body: "檢查更新時將略過此項目，可在「更多動作」選單中取消鎖定" }),
  modsLocked: (count: number) => `已鎖定 ${count} 個模組的版本`,
  modsUnlocked: (count: number) => `已取消鎖定 ${count} 個模組`,
  modsLockFailed: (count: number) => `${count} 個模組鎖定失敗`,
  modsUnlockFailed: (count: number) => `${count} 個模組取消鎖定失敗`,
  rolledBack: (name: string, from: string, to: string) => ({ title: `已回復 ${name}`, body: `${to} → ${from}` }),
  cannotRollback: "此記錄無法回復",
  instanceDeleted: (name: string, worlds: number) =>
    worlds > 0 ? { title: `已刪除「${name}」`, body: `${worlds} 個存檔已移至資源回收筒` } : { title: `已刪除「${name}」` },
  playRecordsLagging: (name: string) => ({ title: `「${name}」的遊玩記錄未能同步更新`, body: "之後將自動補齊" }),
  accountDeleted: (name: string) => `已刪除帳號 ${name}`,
  accountSwitched: (name: string) => `已切換至 ${name}`,
  instanceSelected: (name: string) => ({ title: `「${name}」已設為目前實例`, body: "首頁的「繼續遊玩」將顯示此實例" }),
  settingChanged: (name: string, item: string, value: string) => ({ title: joinMixed(`「${name}」的`, item, `已變更為 ${value}`), body: "下次啟動時生效" }),
  networkRestored: (failed: number) => (failed === 0 ? { title: "網路已恢復" } : { title: "網路已恢復", body: `有 ${failed} 個下載失敗` }),
  retryAllAction: "全部重試",
  copyFailed: "複製失敗",
  pinLimit: "側邊欄最多釘選 5 個實例，請先取消釘選其中一個",
  loggedIn: (name: string) => `已登入 ${name}`,
  offlineAdded: (name: string) => `已新增離線帳號 ${name}`,
  authlibAdded: (name: string, server: string) => ({ title: `已新增 ${name}`, body: `外置登入 · ${server}` }),
  continuingLaunch: (instance: string) => `正在啟動「${instance}」`,
  templateSaved: (instance: string) => ({ title: `已將「${instance}」的設定儲存為預設`, body: "建立實例時可在確認步驟沿用" }),
  templateCleared: "已清除預設設定",
  offlineLaunched: (name: string) => ({ title: `「${name}」以離線方式啟動`, body: "本次只能進行單人遊戲，無法使用多人伺服器與 Realms" }),
  assetsMissingInGame: (name, effects) => ({
    title: `「${name}」的部分資源檔案未下載完成`,
    body: `本次遊戲可能${effects.map((effect) => ASSET_EFFECT[effect]).join("、")}。下次啟動前將再次補齊`,
  }),
  viewCrashAction: "檢視診斷",
  autoBackupFailed: (instance: string, message: string) => ({ title: `「${instance}」的自動備份未完成`, body: message }),
  backupsNotMoved: (name: string, path: string) => ({ title: `「${name}」的存檔備份未能一併重新命名`, body: `備份仍在 ${path}` }),
  backupDeleted: { title: "已刪除一份備份", body: "已移至資源回收筒" },
  worldTrashed: (world: string) => ({ title: `已將「${world}」移至資源回收筒` }),
  gameReattached: (name: string) => `已重新連接仍在執行的「${name}」`,
  brokenGameRecord: (path: string, movedTo: string | null) => ({
    title: "無法讀取上次關閉時執行中的遊戲記錄",
    body: `${movedTo === null ? `記錄未能移走，仍在 ${path}` : `記錄已移至 ${movedTo}`}。該次遊戲的遊玩時間與崩潰診斷將不會補記`,
  }),
  copyErrorAction: "複製錯誤訊息",
  openFolderAction: "開啟資料夾",
} satisfies Copy<typeof zh.TOAST_COPY>;

export const ACTION_ERROR = {
  discardExportLeftovers: "無法清理上次未完成的匯出檔案",
  launch: (name: string) => `「${name}」啟動失敗`,
  stop: "無法結束遊戲處理程序",
  selectAccount: "無法切換帳號",
  removeAccount: "無法刪除帳號",
  refreshAccount: "無法重新整理帳號",
  addOffline: "無法新增離線帳號",
  microsoftLogin: "無法開始 Microsoft 登入",
  authlib: "外置登入未完成",
  createInstance: "無法開始建立實例",
  importModpack: "無法開始匯入整合包",
  exportModpack: "無法開始匯出整合包",
  moveInstance: "無法開始移動實例",
  cloneInstance: "無法複製實例",
  upgradeInstance: "無法開始升級",
  revertUpgrade: "無法回復至升級前",
  revealExport: "無法開啟匯出檔案所在的資料夾",
  repair: "無法開始補齊遊戲檔案",
  reinstallLoader: `無法開始${REINSTALL_LOADER_LABEL}`,
  deleteInstance: (name: string) => `無法刪除「${name}」`,
  renameInstance: "無法重新命名實例",
  instanceSettings: "實例設定未儲存",
  importCoverImage: "無法將圖片套用到實例卡片",
  settings: "設定未儲存",
  gameDirectory: "無法切換遊戲目錄",
  pin: "側邊欄釘選未儲存",
  selectInstance: "無法設為目前實例",
  toggleMod: "模組開關未生效",
  addMod: "無法新增模組",
  removeMod: "無法移除模組",
  updateMods: "無法檢查模組更新",
  updateHold: "更新檢查設定未儲存",
  switchModVersion: "無法變更模組版本",
  install: "無法加入下載佇列",
  updateModpack: "無法開始更新整合包",
  probeNetwork: "無法偵測網路連線",
  rollback: "無法回復",
  saveTemplate: "無法儲存預設設定",
  clearTemplate: "無法清除預設設定",
  cancelTask: "無法取消任務",
  openFolder: "無法開啟資料夾",
  backupWorld: "無法開始備份存檔",
  restoreWorld: "無法開始還原存檔",
  exportWorld: "無法開始匯出存檔",
  deleteWorldBackup: "無法刪除此備份",
  findWorlds: "無法讀取存檔",
  importWorlds: "無法開始匯入存檔",
  copyWorlds: "無法開始複製存檔",
  renameWorld: "無法重新命名存檔",
  trashWorld: "無法將存檔移至資源回收筒",
  installJava: "無法開始下載 Java",
  updateJava: "無法開始更新 Java",
  dedicatedGpu: "無法改用獨立顯示卡",
  servers: "伺服器清單未儲存",
  firstRun: "無法儲存首次設定",
  saveJournal: "下載任務記錄未儲存",
  loadCrash: "無法讀取崩潰報告",
  recoverGame: "無法重新連接仍在執行的遊戲",
  backfillSessionLog: "無法讀取本次遊戲重新連接前的記錄",
  refreshInstances: "無法重新整理實例清單",
  refreshAccounts: "無法重新整理帳號清單",
  artStatus: "無法讀取原版材質狀態",
  cancelLogin: "無法取消 Microsoft 登入",
  relogin: "無法重新登入",
  readInstanceSettings: "無法讀取實例設定",
  subscribe: "後端事件訂閱失敗",
  landTask: (title: string) => joinMixed(title, "已完成，後續設定未寫入"),
} satisfies Copy<typeof zh.ACTION_ERROR>;

export const FOREIGN_ACTION_ERROR = {
  scan: "無法尋找其他啟動器的實例",
  importInstance: "無法開始匯入實例",
  readSettings: "無法讀取版本設定",
  applySettings: "無法寫入版本設定",
} satisfies Copy<typeof zh.FOREIGN_ACTION_ERROR>;

export const GAME_DIR_SWITCH_COPY = {
  busyReason: "有遊戲或下載正在進行，結束後才能切換",
  unavailableReason: "無法存取此位置，不能切換",
  bangError: "路徑中不能包含「!」，否則 Java 無法讀取該位置的遊戲檔案",
  confirmTitle: (name: string) => `切換至「${name}」？`,
  confirmBody: "實例庫將切換為此目錄中的實例。原目錄中的檔案不會被移動或刪除。",
  confirmLabel: "切換",
  emptyTitle: "此目錄中尚無實例",
  emptyBody: (name: string, versions: number) => `「${name}」中有 ${versions} 個版本。切換時不會移動檔案。`,
  emptyAction: (name: string) => joinMixed("切換至", name),
} satisfies Copy<typeof zh.GAME_DIR_SWITCH_COPY>;

export const BOOT_SLICE_ERROR = {
  settings: "無法讀取設定",
  accounts: "無法讀取帳號清單",
  instances: "無法讀取實例清單",
  pins: "無法讀取側邊欄釘選",
  tasks: "無法讀取下載任務記錄",
  firstRun: "無法讀取首次啟動狀態",
} satisfies Copy<typeof zh.BOOT_SLICE_ERROR>;

// ---------------------------------------------------------------- 确认对话框

/** 放进「」里的文字：任务标题自己带直角引号时，内层换成『』。 */
function quoted(text: string): string {
  return `「${text.replaceAll("「", "『").replaceAll("」", "』")}」`;
}

export const CONFIRM_COPY = {
  cancel: "取消",
  keepDownloading: "繼續下載",
  keepTasks: "不取消",
  stopGame: (name: string) => ({
    title: "結束遊戲？",
    body: `將直接結束「${name}」的遊戲處理程序，未儲存的進度可能遺失。如需正常離開，請在遊戲選單中儲存並離開。`,
    confirmLabel: "結束遊戲",
  }),
  cancelCreate: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」尚未安裝完成，取消後此實例將被刪除。`,
    confirmLabel: "取消任務",
  }),
  cancelImport: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」尚未安裝完成，取消後此實例將被刪除。已下載的檔案將保留 7 天，期間再次安裝此整合包時無需重新下載。`,
    confirmLabel: "取消任務",
  }),
  cancelRepair: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `「${instance}」的檔案將維持不完整。之後可再次點選「修復實例」。`,
    confirmLabel: "取消任務",
  }),
  cancelModpackUpdate: (taskTitle: string, instance: string) => ({
    title: `取消${quoted(taskTitle)}？`,
    body: `若在開始取代檔案前取消，「${instance}」會維持原狀；一旦開始取代，將執行到完成為止。`,
    confirmLabel: "取消任務",
  }),
  cancelAll: (count: number, body: string) => ({ title: `取消全部 ${count} 個任務？`, body, confirmLabel: "全部取消" }),
  cancelAllBody: {
    creating: (creating: number) => `正在建立的 ${creating} 個實例將被刪除。`,
    repairing: (repairing: number) => `正在修復的 ${repairing} 個實例將維持檔案不完整。`,
    creatingAndRepairing: (creating: number, repairing: number) => `正在建立的 ${creating} 個實例將被刪除，正在修復的 ${repairing} 個實例將維持檔案不完整。`,
    downloads: "已下載的部分將被捨棄。",
    unfinished: "尚未完成的部分將被捨棄。",
  },
  restoreWorld: (world: string, moment: string) => ({
    title: `還原「${world}」的備份？`,
    body: `存檔將還原到 ${moment} 備份時的狀態。目前的存檔將移至資源回收筒，需要時可從資源回收筒還原。`,
    confirmLabel: "還原備份",
  }),
  trashWorld: (world: string) => ({
    title: `將「${world}」移至資源回收筒？`,
    body: "需要時可從資源回收筒還原。此存檔的備份將保留。",
    confirmLabel: "移至資源回收筒",
  }),
  sameAccount: (next: string, other: string, account: string) => ({
    title: `使用同一帳號啟動「${next}」？`,
    body: `「${other}」正在使用帳號 ${account}。兩個遊戲進入同一伺服器時，後進入的遊戲將使先進入的遊戲中斷連線。請勿讓兩個遊戲同時加入伺服器。好友看到的線上狀態以最後加入的為準。`,
    confirmLabel: "啟動",
  }),
  closeWithOneSession: `遊戲將繼續執行。遊戲結束前重新開啟${APP_NAME_ZH_TW}可重新連接本次遊戲，否則不會記錄本次遊戲的遊玩時間與崩潰診斷。`,
  closeWithSessions: (count: number) => `${count} 個遊戲將繼續執行。遊戲結束前重新開啟${APP_NAME_ZH_TW}可重新連接這些遊戲，否則不會記錄這些遊戲的遊玩時間與崩潰診斷。`,
  closeWithDownloads: (count: number) => `仍有 ${count} 個下載未完成，關閉後將中斷。下次開啟時可重試。`,
  closeWithTasks: (count: number) => `仍有 ${count} 個任務未完成，關閉後將中斷。下次開啟時可重試。`,
  closeWithBackups: (count: number) => `有 ${count} 個實例正在自動備份存檔，關閉後此次備份將無法完成。`,
  closeBody: (sentences: readonly string[]) => sentences.join(""),
  closeTitle: `關閉${APP_NAME_ZH_TW}？`,
  closeConfirm: `關閉${APP_NAME_ZH_TW}`,
} satisfies Copy<typeof zh.CONFIRM_COPY>;
